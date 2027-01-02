use super::*;
use crate::editor_owner::SearchScope;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use texzi_markdown::{
    analysis::OutlineResult,
    outline::{Entry, OutlineError},
};

const OUTLINE_BREAKPOINT: f32 = 600.0;
const OUTLINE_MIN_WIDTH: f32 = 180.0;
const OUTLINE_MAX_WIDTH: f32 = 340.0;
const OUTLINE_DEFAULT_WIDTH: f32 = 234.0;
const OUTLINE_MARGIN: f32 = 14.0;
const OUTLINE_EDGE_GAP: f32 = 8.0;
const OUTLINE_HEADER: f32 = 44.0;
const RAIL_WIDTH: f32 = 40.0;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outline {
    Loading,
    Limited,
    Unavailable,
    Ready(u64, Arc<[Entry]>, bool),
}

impl Outline {
    fn analyzed(revision: u64, result: OutlineResult) -> Self {
        match result {
            Ok((entries, truncated)) => Self::Ready(revision, entries, truncated),
            Err(OutlineError::Limited) => Self::Limited,
            Err(OutlineError::Unavailable) => Self::Unavailable,
        }
    }
}

#[cfg(test)]
use texzi_markdown::outline::extract;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Outline,
    Minimap,
}

impl Kind {
    fn width(self) -> f32 {
        match self {
            Self::Outline => OUTLINE_DEFAULT_WIDTH,
            Self::Minimap => 64.0,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Outline => crate::i18n::text("outline.documentOutline"),
            Self::Minimap => crate::i18n::text("outline.codeMinimap"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy)]
pub(super) struct PaneState {
    width: Signal<f32>,
    height: Signal<f32>,
    pub(super) rich_reading_view: Signal<Option<nsh_core::NodeId>>,
    outline_width: Signal<f32>,
    outline_hovered: Signal<bool>,
    collapsed: Signal<bool>,
    drawer: Signal<bool>,
    pub(super) viewport: Signal<(u32, u32)>,
}

impl PaneState {
    pub(super) fn new() -> Self {
        Self {
            width: signal(0.0),
            height: signal(0.0),
            rich_reading_view: signal(None),
            outline_width: signal(OUTLINE_DEFAULT_WIDTH),
            outline_hovered: signal(false),
            collapsed: signal(false),
            drawer: signal(false),
            viewport: signal((0, 0)),
        }
    }

    pub(super) fn rich_view_mounted(self, node: nsh_core::NodeId) {
        self.rich_reading_view.set(Some(node));
    }

    pub(super) fn rich_view_unmounted(self, node: nsh_core::NodeId) {
        if untracked(|| self.rich_reading_view.try_get()) == Some(Some(node)) {
            self.rich_reading_view.try_set(None);
        }
    }

    fn narrow(self, shell: &Shell, kind: Kind) -> bool {
        match kind {
            Kind::Outline => {
                self.width.get() < OUTLINE_BREAKPOINT
                    || shell.visible_split().is_some()
                    || shell.settings_pane.get().is_some()
            }
            Kind::Minimap => self.width.get() < 240.0 + kind.width(),
        }
    }

    fn open(self, shell: &Shell, kind: Kind) -> bool {
        if self.narrow(shell, kind) {
            self.drawer.get() || (kind == Kind::Outline && self.outline_hovered.get())
        } else {
            !self.collapsed.get()
        }
    }

    fn outline_limit(self) -> f32 {
        (self.height.get() - 2.0 * OUTLINE_MARGIN).max(0.0)
    }
}

fn kind(doc: &Document) -> Option<Kind> {
    if !doc.editable_body_ready() {
        return None;
    }
    let language = doc.source_language()?;
    match (language == source_highlight::MARKDOWN, doc.displayed_rich()) {
        (true, true) => Some(Kind::Outline),
        (false, false) => Some(Kind::Minimap),
        _ => None,
    }
}

fn configured(shell: &Shell, doc: &Document) -> Option<(Side, Kind)> {
    if shell.zen.get() {
        return None;
    }
    configured_accessory(shell, doc)
}

fn configured_accessory(shell: &Shell, doc: &Document) -> Option<(Side, Kind)> {
    let kind = kind(doc)?;
    if kind == Kind::Minimap && shell.preference(settings::MINIMAP_STYLE) == "off" {
        return None;
    }
    let side = match shell.preference(settings::MINIMAP).as_str() {
        Some("left") => Side::Left,
        Some("right") => Side::Right,
        _ if kind == Kind::Minimap => Side::Right,
        _ => return None,
    };
    Some((side, kind))
}

pub(super) fn minimap_visible(shell: &Shell, doc: &Document) -> bool {
    configured(shell, doc)
        .is_some_and(|(_, kind)| kind == Kind::Minimap && doc.auxiliary.open(shell, kind))
}

pub(super) fn command_available(shell: &Shell) -> bool {
    !shell.zen.get() && shell.current().is_some_and(|doc| kind(&doc).is_some())
}

pub(super) fn dismiss_drawer(shell: &Shell) -> bool {
    let Some(doc) = shell.current() else {
        return false;
    };
    if !visible_drawer(shell, &doc) {
        return false;
    }
    doc.auxiliary.drawer.set(false);
    doc.auxiliary.outline_hovered.set(false);
    shell.focus_active_page();
    true
}

pub(super) fn visible_drawer(shell: &Shell, doc: &Document) -> bool {
    configured(shell, doc).is_some_and(|(_, kind)| {
        doc.auxiliary.narrow(shell, kind) && doc.auxiliary.open(shell, kind)
    })
}

#[cfg(test)]
pub(super) fn drawer_open(doc: &Document) -> bool {
    doc.auxiliary.drawer.get()
}

pub(super) fn toggle(shell: &Rc<Shell>) {
    if shell.escape_blocked() || !command_available(shell) {
        return;
    }
    let Some(doc) = shell.current() else { return };
    let Some(kind) = kind(&doc) else { return };
    let pane = doc.auxiliary;
    if configured(shell, &doc).is_none() {
        let root = shell.root.get();
        let (setting, value) = match kind {
            Kind::Outline => (settings::MINIMAP, "right"),
            Kind::Minimap => (settings::MINIMAP_STYLE, "lines"),
        };
        let (_, source) = shell.settings.effective(setting, root.as_deref());
        let scope = root.as_deref().filter(|_| source == "当前文件夹");
        if !shell.settings.apply(setting, scope, Some(value.into())) {
            return;
        }
        pane.collapsed.set(false);
        pane.drawer.set(pane.narrow(shell, kind));
    } else if pane.narrow(shell, kind) {
        pane.outline_hovered.set(false);
        pane.drawer.update(|open| *open = !*open);
        if !pane.drawer.get_untracked() {
            shell.focus_active_page();
        }
    } else {
        pane.collapsed.update(|collapsed| *collapsed = !*collapsed);
    }
}

#[derive(Clone)]
struct Scope {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
}

impl Scope {
    fn live(&self) -> bool {
        let shell = &self.shell;
        let document = if self.second {
            shell.visible_split()
        } else {
            shell.primary()
        };
        !shell.settings_active()
            && !shell.modal.get()
            && self.doc.pending_mode.get_untracked().is_none()
            && document.is_some_and(|doc| Rc::ptr_eq(&doc, &self.doc))
    }

    fn activate(&self) -> bool {
        if !self.live() || self.shell.escape_blocked() || self.doc.gate.busy() {
            return false;
        }
        self.shell.leave_editor_document(Some(self.doc.id));
        self.shell.second_active.set(self.second);
        true
    }

    fn focus_editor(&self) {
        if self.live() && self.shell.second_active.get_untracked() == self.second {
            self.shell.focus_group(if self.second { 2 } else { 1 });
        }
    }

    fn visible(&self, kind: Kind) -> bool {
        configured(&self.shell, &self.doc)
            .is_some_and(|(_, active)| active == kind && self.doc.auxiliary.open(&self.shell, kind))
    }

    fn scroll_code(&self, line: u32) {
        if self.visible(Kind::Minimap)
            && self.activate()
            && let Some(api) = self.doc.reference.api::<EditorApi>()
        {
            api.scroll_to_line(line);
        }
    }
}

pub(super) fn layout(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    content: impl IntoElement,
) -> impl IntoElement {
    let pane = doc.auxiliary;
    let scope = Scope { shell, doc, second };
    let config_scope = scope.clone();
    let config = computed(move || configured(&config_scope.shell, &config_scope.doc));
    let narrow_scope = scope.clone();
    let narrow = computed(move || {
        config
            .get()
            .is_some_and(|(_, kind)| pane.narrow(&narrow_scope.shell, kind))
    });
    let side = computed(move || {
        config.get().map(|(side, kind)| {
            if kind == Kind::Outline && narrow.get() {
                Side::Right
            } else {
                side
            }
        })
    });
    let drawer_scope = scope.clone();
    let previous_style = Cell::new(None);
    effect(move || {
        let shell = &drawer_scope.shell;
        if kind(&drawer_scope.doc) == Some(Kind::Minimap) {
            let style = shell.preference(settings::MINIMAP_STYLE);
            let enabled = style != "off";
            if previous_style
                .replace(Some(style.clone()))
                .is_some_and(|old| old != style)
                && enabled
            {
                pane.collapsed.set(false);
            }
        }
        let usable = configured_accessory(shell, &drawer_scope.doc)
            .is_some_and(|(_, kind)| shell.zen_layout_is_transient() || pane.narrow(shell, kind));
        if !usable
            || shell.second_active.get() != second
            || shell.modal.get()
            || shell.settings_active()
        {
            pane.drawer.set(false);
        }
        if !usable || shell.zen.get() || shell.modal.get() || shell.settings_active() {
            pane.outline_hovered.set(false);
        }
    });
    let trigger_scope = scope.clone();
    view()
        .relative()
        .test_id("texzi.editor.accessory.group")
        .flex_row()
        .style_when(
            move || side.get() == Some(Side::Left),
            |row| row.flex_row_reverse(),
        )
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let width = bounds.size.width.0;
            if width.is_finite() && pane.width.get_untracked() != width {
                pane.width.set(width);
            }
            let height = bounds.size.height.0;
            if height.is_finite() && pane.height.get_untracked() != height {
                pane.height.set(height);
            }
        })
        .child(content)
        .child(dynamic(move || {
            let (_, kind) = config.get()?;
            if kind == Kind::Outline {
                return Some(outline_dock(scope.clone(), pane, side, narrow).into_element());
            }
            Some(if pane.open(&scope.shell, kind) {
                minimap_surface(scope.clone(), pane, side, narrow).into_element()
            } else {
                trigger(trigger_scope.clone(), pane, kind, side, narrow).into_element()
            })
        }))
}

fn trigger(
    scope: Scope,
    pane: PaneState,
    kind: Kind,
    side: Memo<Option<Side>>,
    narrow: Memo<bool>,
) -> impl IntoElement {
    view()
        .test_id("texzi.editor.accessory.trigger")
        .absolute()
        .top(px(4.0))
        .z_index(2)
        .style_when(move || side.get() == Some(Side::Left), |v| v.left(px(4.0)))
        .style_when(
            move || side.get() == Some(Side::Right),
            |v| v.right(px(4.0)),
        )
        .child(
            icon_button(OUTLINE_ICON, kind.title(), 26.0, 14.0).on_press(move |_: &()| {
                if scope.activate() {
                    if narrow.get_untracked() {
                        pane.drawer.set(true);
                    } else {
                        pane.collapsed.set(false);
                    }
                }
            }),
        )
}

fn minimap_surface(
    scope: Scope,
    pane: PaneState,
    side: Memo<Option<Side>>,
    narrow: Memo<bool>,
) -> impl IntoElement {
    let kind = Kind::Minimap;
    let close = scope.clone();
    let dismiss = element_ref();
    let pending_focus = Cell::new(narrow.get_untracked());
    let drawer_focus = scope.clone();
    let focus_epoch = scope.shell.goto_line.focus_epoch();
    let scroll = scope.clone();
    view()
        .test_id("texzi.editor.accessory.surface")
        .role(AccessibilityRole::Group)
        .label(kind.title())
        .w(px(kind.width()))
        .max_w(relative(1.0))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .bg(|| color("paper-subtle"))
        .border_color(shell_divider)
        .style_when(
            move || side.get() == Some(Side::Left),
            |v| v.border_r(shell_border),
        )
        .style_when(
            move || side.get() == Some(Side::Right),
            |v| v.border_l(shell_border),
        )
        .style_when(
            move || narrow.get(),
            |v| v.absolute().top_0().bottom_0().z_index(3),
        )
        .style_when(
            move || narrow.get() && side.get() == Some(Side::Left),
            |v| v.left_0(),
        )
        .style_when(
            move || narrow.get() && side.get() == Some(Side::Right),
            |v| v.right_0(),
        )
        .on_layout(move |_: &Bounds<Points>| {
            if dismiss.node().is_some()
                && pending_focus.replace(false)
                && drawer_focus.live()
                && drawer_focus.shell.second_active.get_untracked() == drawer_focus.second
                && drawer_focus.shell.goto_line.focus_epoch() == focus_epoch
            {
                dismiss.focus();
            }
        })
        .child(
            view()
                .h(px(28.0))
                .flex_shrink_0()
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    icon_button(
                        CLOSE_ICON,
                        crate::i18n::text("outline.collapseEditorSidebar"),
                        24.0,
                        12.0,
                    )
                    .element_ref(&dismiss)
                    .on_press(move |_: &()| {
                        if close.activate() {
                            if pane.narrow(&close.shell, kind) {
                                pane.drawer.set(false);
                            } else {
                                pane.collapsed.set(true);
                            }
                            close.focus_editor();
                        }
                    }),
                ),
        )
        .child(minimap::render(
            scope.doc.source.clone(),
            pane.viewport,
            move || scope.shell.preference(settings::MINIMAP_STYLE) == "blocks",
            move |line| {
                scroll.scroll_code(line);
            },
        ))
}

fn outline_dock(
    scope: Scope,
    pane: PaneState,
    side: Memo<Option<Side>>,
    narrow: Memo<bool>,
) -> impl IntoElement {
    let (outline, active_byte) = outline_state(&scope.doc);
    let branches = Rc::new(RefCell::new(Vec::new()));
    let dismiss = element_ref();
    let rail = scope.clone();
    let card = scope.clone();
    let collapsed = scope.clone();
    view()
        .test_id("texzi.editor.outline.dock")
        .relative()
        .w(move || {
            px(if narrow.get() {
                RAIL_WIDTH
            } else if pane.collapsed.get() {
                0.0
            } else {
                pane.outline_width.get() + 2.0 * OUTLINE_EDGE_GAP
            })
        })
        .flex_shrink_0()
        .z_index(3)
        .pointer_events(PointerEvents::BoxNone)
        .on_mouse_leave(move |_: &MouseEvent| pane.outline_hovered.set(false))
        .child(when(narrow, move || {
            let hover = rail.clone();
            let open = rail.clone();
            outline_ruler(outline, active_byte, pane)
                .test_id(if rail.second {
                    "texzi.editor.outline.ruler.secondary"
                } else {
                    "texzi.editor.outline.ruler"
                })
                .on_mouse_enter(move |_: &MouseEvent| {
                    if hover.live() && !hover.shell.escape_blocked() && !hover.doc.gate.busy() {
                        pane.outline_hovered.set(true);
                    }
                })
                .on_press(move |_: &()| {
                    if open.activate() {
                        let was_open = pane.drawer.get_untracked();
                        pane.drawer.set(!was_open);
                        if was_open {
                            pane.outline_hovered.set(false);
                            open.focus_editor();
                        } else if dismiss.node().is_some() {
                            dismiss.focus();
                        }
                    }
                })
        }))
        .child(when(
            move || !narrow.get() && pane.collapsed.get(),
            move || trigger(collapsed.clone(), pane, Kind::Outline, side, narrow),
        ))
        .child(when(
            {
                let scope = scope.clone();
                move || scope.visible(Kind::Outline)
            },
            move || {
                outline_card(
                    card.clone(),
                    pane,
                    side,
                    narrow,
                    dismiss,
                    outline,
                    active_byte,
                    branches.clone(),
                )
            },
        ))
}

fn outline_ruler(
    outline: Signal<Outline>,
    active_byte: Memo<Option<usize>>,
    pane: PaneState,
) -> View {
    view()
        .role(AccessibilityRole::Button)
        .label(Kind::Outline.title())
        .focusable(true)
        .absolute()
        .right_0()
        .top(px(OUTLINE_MARGIN))
        .w(px(RAIL_WIDTH))
        .max_h(move || px(pane.outline_limit()))
        .overflow_hidden()
        .min_h(px(0.0))
        .items_end()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .border(shell_border)
        .border_color(shell_divider)
        .bg(outline_paper)
        .app_class(CONTROL_STATES)
        .child(dynamic(move || {
            let Outline::Ready(_, entries, _) = outline.get() else {
                return shell_glyph(OUTLINE_ICON, 14.0).into_element();
            };
            if entries.is_empty() {
                return shell_glyph(OUTLINE_ICON, 14.0).into_element();
            }
            let available = ((pane.outline_limit() - 16.0) / 9.0) as usize;
            let count = entries.len().min(available.clamp(1, 24));
            let headings = entries.clone();
            let active = computed(move || {
                let byte = active_byte.get()?;
                active_entry(&headings, byte).map(|index| index * count / headings.len())
            });
            view()
                .items_end()
                .gap(px(6.0))
                .children((0..count).map(move |index| {
                    // Sample long outlines evenly and mark the bucket of the current heading.
                    let heading = &entries[index * entries.len() / count];
                    view()
                        .w(px(20.0 - heading.depth.min(4) as f32 * 3.0))
                        .h(px(3.0))
                        .rounded(px(3.0))
                        .bg(move || {
                            color(if active.get() == Some(index) {
                                "iris"
                            } else {
                                "muted-readable"
                            })
                        })
                }))
                .into_element()
        }))
}

fn outline_paper() -> AdaptiveColor {
    let paper = color("paper");
    if outline_glass() {
        AdaptiveColor::new(paper.light.alpha(0.90), paper.dark.alpha(0.92))
    } else {
        paper
    }
}

fn outline_glass() -> bool {
    nsh_core::element::tokens().number("workbench-mica") == Some(1.0)
}

fn outline_card(
    scope: Scope,
    pane: PaneState,
    side: Memo<Option<Side>>,
    narrow: Memo<bool>,
    dismiss: ElementRef,
    outline: Signal<Outline>,
    active_byte: Memo<Option<usize>>,
    branches: Rc<RefCell<Vec<ClosedBranch>>>,
) -> impl IntoElement {
    let close = scope.clone();
    let drawer_focus = scope.clone();
    let pending_focus = Cell::new(narrow.get_untracked() && pane.drawer.get_untracked());
    let focus_epoch = scope.shell.goto_line.focus_epoch();
    let prefs = scope.shell.clone();
    let range = computed(move || {
        settings::outline_range(&prefs.preference(settings::OUTLINE_RANGE)).unwrap_or((1, 5))
    });
    let depth = signal(None::<u8>);
    effect(move || {
        range.get();
        depth.set(None);
    });
    let limits = computed(move || {
        let (lo, hi) = range.get();
        (lo, depth.get().unwrap_or(hi).clamp(lo, hi))
    });
    view()
        .test_id("texzi.editor.accessory.surface")
        .role(AccessibilityRole::Group)
        .label(Kind::Outline.title())
        .absolute()
        .top(px(OUTLINE_MARGIN))
        .w(move || {
            let width = pane.outline_width.get();
            if narrow.get() {
                px(width.min((pane.width.get() - RAIL_WIDTH - OUTLINE_EDGE_GAP).max(0.0)))
            } else {
                px(width)
            }
        })
        .max_h(move || px(pane.outline_limit()))
        .min_h(px(0.0))
        .overflow_hidden()
        .rounded(px(10.0))
        .border(shell_border)
        .border_color(shell_divider)
        .bg(outline_paper)
        .style_when(outline_glass, |v| v.backdrop_blur(px(14.0)))
        .style_when(
            move || side.get() == Some(Side::Left),
            |v| v.left(px(OUTLINE_EDGE_GAP)),
        )
        .style_when(
            move || side.get() == Some(Side::Right) && !narrow.get(),
            |v| v.right(px(OUTLINE_EDGE_GAP)),
        )
        .style_when(move || narrow.get(), |v| v.right(px(RAIL_WIDTH - 1.0)))
        .on_layout(move |_: &Bounds<Points>| {
            if dismiss.node().is_some()
                && pending_focus.replace(false)
                && drawer_focus.live()
                && drawer_focus.shell.second_active.get_untracked() == drawer_focus.second
                && drawer_focus.shell.goto_line.focus_epoch() == focus_epoch
            {
                dismiss.focus();
            }
        })
        .child(
            view()
                .h(px(OUTLINE_HEADER))
                .flex_shrink_0()
                .px(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .border_b(shell_border)
                .border_color(shell_divider)
                .child(
                    text(crate::i18n::text("outline.outline"))
                        .max_w(relative(0.21))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(font_size("meta"))),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.))
                        .px(px(9.))
                        .justify_center()
                        .child(dynamic(move || {
                            let (lo, hi) = range.get();
                            let slider = (lo < hi).then(|| {
                                settings_view::level_slider()
                                    .min(lo as f64)
                                    .max(hi as f64)
                                    .step(1.)
                                    .value(move || {
                                        Some(nsh_base::SliderValue::Single(limits.get().1 as f64))
                                    })
                                    .accessibility_label(Some(SharedString::from(
                                        crate::i18n::text("outline.expandLevel"),
                                    )))
                                    .on_change(move |value: &nsh_base::SliderValue| {
                                        depth.set(Some(value.end() as u8))
                                    })
                            });
                            view().children(slider).child(settings_view::level_ticks(
                                lo,
                                hi,
                                move || limits.get(),
                            ))
                        })),
                )
                .child(
                    icon_button(
                        CLOSE_ICON,
                        crate::i18n::text("outline.collapseEditorSidebar"),
                        24.0,
                        12.0,
                    )
                    .element_ref(&dismiss)
                    .on_press(move |_: &()| {
                        if close.activate() {
                            if narrow.get_untracked() {
                                pane.outline_hovered.set(false);
                                pane.drawer.set(false);
                            } else {
                                pane.collapsed.set(true);
                            }
                            close.focus_editor();
                        }
                    }),
                ),
        )
        .child(document_outline(
            scope,
            limits,
            pane,
            outline,
            active_byte,
            branches,
        ))
        .child(when(
            move || !narrow.get(),
            move || outline_resize_handle(pane, side),
        ))
}

fn outline_resize_handle(pane: PaneState, side: Memo<Option<Side>>) -> impl IntoElement {
    // Match the Windows RangeValue provider's SmallChange in logical pixels.
    const STEP: f32 = (OUTLINE_MAX_WIDTH - OUTLINE_MIN_WIDTH) / 20.0;
    let set_width = move |width: f32| {
        pane.outline_width
            .set(width.clamp(OUTLINE_MIN_WIDTH, OUTLINE_MAX_WIDTH));
    };
    let start = stored(None::<(f32, Side)>);
    let resize = move |event: &ResponderEvent| {
        if let Some((width, side)) = start.get() {
            let delta = event.gesture.delta.x.0;
            let delta = if side == Side::Left { delta } else { -delta };
            set_width(width + delta);
        }
    };
    view()
        .test_id("texzi.editor.outline.resize")
        .absolute()
        .top_0()
        .bottom_0()
        .z_index(2)
        .w(px(6.0))
        .cursor(Cursor::ColResize)
        .role(AccessibilityRole::Adjustable)
        .label(crate::i18n::text("outline.resizeOutline"))
        .accessibility_value(move || {
            Some(nsh_core::AccessibilityValue {
                min: Some(OUTLINE_MIN_WIDTH),
                max: Some(OUTLINE_MAX_WIDTH),
                now: Some(pane.outline_width.get()),
                ..Default::default()
            })
        })
        .accessibility_actions(
            ["increment", "decrement"]
                .map(|name| nsh_core::AccessibilityActionDef {
                    name: name.into(),
                    label: None,
                })
                .to_vec(),
        )
        .on_accessibility_action(move |name: &str| {
            let delta = match name {
                "increment" => STEP,
                "decrement" => -STEP,
                _ => return,
            };
            set_width(pane.outline_width.get_untracked() + delta);
        })
        .style_when(move || side.get() == Some(Side::Left), |v| v.right_0())
        .style_when(move || side.get() == Some(Side::Right), |v| v.left_0())
        .group()
        .items_center()
        .justify_center()
        .child(
            view()
                .w(px(2.0))
                .h(relative(0.8))
                .rounded(px(2.0))
                .app_class("group-hover:bg-iris"),
        )
        .claim_touches(TouchClaim::on_start().ask(|request: &ClaimRequest| request.claim()))
        .keep_touches(true)
        .on_responder_grant(move |_: &ResponderEvent| {
            start.replace(
                side.get_untracked()
                    .map(|side| (pane.outline_width.get_untracked(), side)),
            );
        })
        .on_responder_move(resize)
        .on_responder_release(move |event: &ResponderEvent| {
            resize(event);
            start.replace(None);
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            start.replace(None);
        })
}

fn description(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(font_size("meta")))
        .text_color(secondary_foreground)
        .px(px(10.0))
        .py(px(5.0))
}

struct ClosedBranch {
    level: u8,
    source: Rc<RefCell<SearchScope>>,
}

impl ClosedBranch {
    fn entry(&self, entries: &[Entry], revision: u64) -> Option<usize> {
        let ranges = self
            .source
            .borrow()
            .ranges(texzi_document::Revision(revision))
            .ok()?;
        let last_author_byte = ranges.first()?.end.checked_sub(1)?;
        entries.iter().position(|entry| {
            entry.branch && entry.level == self.level && entry.span.contains(&last_author_byte)
        })
    }
}

/// A missing caret rectangle during reflow is not a scroll. Only switch
/// from editing to reading after the viewport moves with a stable selection.
#[derive(Clone, Copy, Default)]
struct OutlineFollow {
    last: Option<(u64, Option<usize>, f32)>,
    reading: bool,
}

impl OutlineFollow {
    fn follows_scroll(
        &mut self,
        revision: u64,
        caret: Option<usize>,
        top: f32,
        visible: bool,
    ) -> bool {
        self.reading = !visible
            && match self.last {
                Some((rev, head, old_top)) if rev == revision && head == caret => {
                    self.reading || top != old_top
                }
                Some(_) => false,
                None => top > 0.0,
            };
        self.last = Some((revision, caret, top));
        self.reading
    }
}

fn outline_state(doc: &Rc<Document>) -> (Signal<Outline>, Memo<Option<usize>>) {
    let target = doc.clone();
    let revision = computed(move || target.source.body_snapshot().map(|snap| snap.revision.0));
    let target = doc.clone();
    let outline = signal(Outline::Loading);
    let request_id = Rc::new(Cell::new(0_u64));
    let retired = request_id.clone();
    cleanup(move || retired.set(retired.get().wrapping_add(1)));
    effect(move || {
        let id = request_id.get().wrapping_add(1);
        request_id.set(id);
        let Some(revision) = revision.get() else {
            outline.set(Outline::Unavailable);
            return;
        };
        let Ok(analysis) = target.source.markdown_analysis() else {
            outline.set(Outline::Unavailable);
            return;
        };
        if analysis.outline_exceeds_budget() {
            outline.set(Outline::Limited);
            return;
        }
        if let Some(ready) = analysis.ready_outline() {
            outline.set(Outline::analyzed(revision, ready));
            return;
        }
        if !matches!(outline.get_untracked(), Outline::Ready(..)) {
            outline.set(Outline::Loading);
        }
        let source = Rc::downgrade(&target.source);
        let current = request_id.clone();
        spawn(async move {
            timer(Duration::from_millis(90)).await;
            if current.get() != id {
                return;
            }
            let result = blocking(move || analysis.outline()).await;
            if current.get() == id
                && source.upgrade().is_some_and(|source| {
                    source
                        .search_snapshot()
                        .is_ok_and(|(s, _)| s.revision.0 == revision)
                })
            {
                outline.set(match result {
                    Ok(result) => Outline::analyzed(revision, result),
                    Err(error) => {
                        log::warn!("文档大纲任务失败：{error}");
                        Outline::Unavailable
                    }
                });
            }
        });
    });
    let target = doc.clone();
    let follow = Cell::new(OutlineFollow::default());
    let current = computed(move || {
        let native = target.gate.selection_view();
        native.track_selection();
        let state = native.snapshot().ok()?;
        let caret = state
            .selections
            .ranges
            .get(state.selections.primary)
            .map(|&(_, head)| head);
        // ComponentRef attachment isn't reactive. Subscribe when the current
        // rich view reports its first layout, then track its own reading state.
        let Some(mounted) = target.auxiliary.rich_reading_view.get() else {
            return caret;
        };
        if target.rich_reference.node() != Some(mounted) {
            return caret;
        }
        let Some(api) = target.rich_reference.api::<RichEditorApi>() else {
            return caret;
        };
        let reading = api.visible_reading_anchor();
        let mut next = follow.get();
        let reading_mode = next.follows_scroll(
            state.revision,
            caret,
            api.scroll_top(),
            // Reflow and composition can move the viewport before a caret
            // rectangle exists. Only follow a genuinely offscreen paragraph.
            native.is_composing()
                || api.viewport_caret_top().is_some()
                || api
                    .paragraph_viewport()
                    .is_none_or(|(start, end, h)| end > 0. && start < h),
        );
        follow.set(next);
        if !reading_mode {
            return caret;
        }
        reading
            .and_then(|anchor| {
                target
                    .gate
                    .with_visible_projection(state.revision, |projection| {
                        projection.source_position(anchor.position())
                    })?
            })
            .or(caret)
    });
    // Do not map a new offset through old headings during async analysis.
    let retained = Cell::new(None);
    let active_byte = computed(move || {
        let rev = revision.get();
        let byte = current.get();
        if outline.with(|tree| matches!(tree, Outline::Ready(id, ..) if Some(*id) == rev)) {
            retained.set(byte);
        }
        retained.get()
    });
    (outline, active_byte)
}

/// The height of a one-line row and the distance to the next one.
const ROW_HEIGHT: f32 = 26.0;
const ROW_PITCH: f32 = 28.0;

#[derive(Clone, Copy)]
struct OutlineViewport {
    list: ElementRef,
    height: Signal<f32>,
    offset: Signal<f32>,
    /// They outlive the rows, which every edit makes again.
    selection: selection_motion::Indicator,
    selected: Stored<Option<usize>>,
}

fn reveal_offset(top: f32, height: f32, y: f32, row: f32) -> Option<f32> {
    if height <= 0. || row <= 0. {
        return None;
    }
    let bottom = y + row.min(height);
    if y < top {
        Some(y)
    } else if bottom > top + height {
        Some(bottom - height)
    } else {
        None
    }
}

fn document_outline(
    scope: Scope,
    limits: Memo<(u8, u8)>,
    pane: PaneState,
    outline: Signal<Outline>,
    active_byte: Memo<Option<usize>>,
    branches: Rc<RefCell<Vec<ClosedBranch>>>,
) -> impl IntoElement {
    let pending = scope.doc.pending_mode;
    let focus_scope = scope
        .doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    let viewport = OutlineViewport {
        list: focus_scope,
        height: signal(0.),
        offset: signal(0.),
        selection: selection_motion::Indicator::new(),
        selected: stored(None),
    };
    let scrollbar = nsh_base::native_overlay_scrollbar(focus_scope);
    nsh_core::element::scroll()
        .test_id("texzi.editor.outline.scroll")
        .element_ref(&focus_scope)
        .on_layout(move |b: &Bounds<Points>| {
            scrollbar(b);
            viewport.height.set(b.size.height.0);
        })
        .on_scroll(move |e: &nsh_core::element::ScrollEvent| viewport.offset.set(e.offset.y.0))
        .min_h(px(0.0))
        .max_h(move || {
            px((pane.outline_limit() - OUTLINE_HEADER - 2.0 * shell_border().0).max(0.0))
        })
        .child(dynamic(move || match outline.get() {
            Outline::Loading => {
                description(crate::i18n::text("outline.buildingOutline")).into_element()
            }
            Outline::Limited => {
                description(crate::i18n::text("outline.documentTooLargeForAnAnOutline"))
                    .into_element()
            }
            Outline::Unavailable => {
                description(crate::i18n::text("outline.outlineUnavailable")).into_element()
            }
            Outline::Ready(_, entries, _) if entries.is_empty() => {
                description(crate::i18n::text("outline.noHeadingsToDisplay")).into_element()
            }
            Outline::Ready(revision, entries, truncated) => {
                let rows = visible_levels(
                    &entries,
                    limits.get(),
                    scope.shell.preference(settings::HEADING_NUMBERS) == true,
                );
                if rows.is_empty() {
                    return description(crate::i18n::text("outline.noHeadingsToDisplay"))
                        .into_element();
                }
                outline_rows(
                    viewport,
                    scope.clone(),
                    revision,
                    rows.into(),
                    active_byte,
                    branches.clone(),
                    truncated,
                )
                .into_element()
            }
        }))
}

// Number the complete tree before clipping the displayed range. Rebuild only the
// view's parent indices. Source ranges and the immutable outline remain intact.
fn visible_levels(entries: &[Entry], (lo, hi): (u8, u8), numbered: bool) -> Vec<Entry> {
    let mut path = super::list_display::HeadingPath::default();
    let mut rows: Vec<Entry> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for entry in entries {
        let number = numbered.then(|| path.push(entry.level));
        if entry.level < lo {
            stack.clear();
            continue;
        }
        if entry.level > hi {
            continue;
        }
        let mut row = entry.clone();
        if let Some(number) = number {
            row.title = format!(
                "{number}  {}",
                if row.title.is_empty() {
                    crate::i18n::text("outline.untitledHeading")
                } else {
                    &row.title
                }
            );
        }
        while stack.last().is_some_and(|&i| rows[i].level >= row.level) {
            stack.pop();
        }
        row.parent = stack.last().copied();
        row.depth = stack.len();
        row.branch = false;
        if let Some(i) = row.parent {
            rows[i].branch = true;
        }
        stack.push(rows.len());
        rows.push(row);
    }
    rows
}

fn outline_rows(
    viewport: OutlineViewport,
    scope: Scope,
    revision: u64,
    entries: Arc<[Entry]>,
    active_byte: Memo<Option<usize>>,
    branches: Rc<RefCell<Vec<ClosedBranch>>>,
    truncated: bool,
) -> impl IntoElement {
    let collapsed = signal(
        branches
            .borrow()
            .iter()
            .filter_map(|branch| branch.entry(&entries, revision))
            .collect::<BTreeSet<_>>(),
    );
    let tree = entries.clone();
    let active = computed(move || {
        let byte = active_byte.get()?;
        let index = active_entry(&tree, byte)?;
        Some(collapsed.with(|set| nearest_visible(&tree, index, set)))
    });
    // Core reports layout before native culling. Track the active row,
    // without subscribing to manual outline scrolls or requesting focus.
    let frames: Rc<Vec<_>> = Rc::new(
        entries
            .iter()
            .map(|_| signal(None::<Bounds<Points>>))
            .collect(),
    );
    let layout = frames.clone();
    let places = frames.clone();
    let target = computed(move || {
        let index = active.get()?;
        let place = places[index].get().map(|b| {
            let (at, size) = selection_motion::inset(b.origin.y.0, b.size.height.0, 4.0);
            selection_motion::Target::new(at, size, ROW_PITCH)
        });
        Some((index, place))
    });
    viewport
        .selection
        .follow_from(viewport.selected, target, move || {
            let top = viewport.offset.get();
            Some((top, top + viewport.height.get()))
        });
    effect(move || {
        let Some(index) = active.get() else { return };
        let Some(b) = layout[index].get() else { return };
        if let Some(y) = reveal_offset(
            viewport.offset.get_untracked(),
            viewport.height.get(),
            b.origin.y.0,
            b.size.height.0,
        ) {
            viewport
                .list
                .scroll_to(nsh_core::geometry::point(px(0.), px(y)), false);
        }
    });
    let controls = Rc::new(
        (0..entries.len())
            .map(|_| element_ref())
            .collect::<Vec<_>>(),
    );
    let focused = signal(None::<usize>);
    let edit_tree = entries.clone();
    let native = scope.doc.source.clone();
    let fold: Rc<dyn Fn(usize, bool)> = Rc::new(move |index, close| {
        if !native
            .search_snapshot()
            .is_ok_and(|(snapshot, _)| snapshot.revision.0 == revision)
        {
            return;
        }
        let mut branches = branches.borrow_mut();
        branches.retain(|mark| {
            // Changing the depth can temporarily hide a valid fold bookmark.
            // Only erase entries resolved to this row, or invalidated by editing.
            mark.source
                .borrow()
                .ranges(texzi_document::Revision(revision))
                .is_ok()
                && mark.entry(&edit_tree, revision) != Some(index)
        });
        if close {
            let entry = &edit_tree[index];
            let start = entry
                .content
                .min(entry.span.end.saturating_sub(1))
                .max(entry.span.start);
            let Ok(source) = native.freeze_search_scope(&[(start, entry.span.end)]) else {
                return;
            };
            branches.push(ClosedBranch {
                level: entry.level,
                source,
            });
        }
        collapsed.set(
            branches
                .iter()
                .filter_map(|mark| mark.entry(&edit_tree, revision))
                .collect(),
        );
    });
    let tree = entries.clone();
    let keys = controls.clone();
    let by_key = fold.clone();
    effect(move || {
        let Some(index) = focused.get() else { return };
        for key in ["up", "down", "left", "right"] {
            let entries = tree.clone();
            let controls = keys.clone();
            let fold = by_key.clone();
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| {
                    let target = match key {
                        "left"
                            if entries[index].branch
                                && !collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, true);
                            None
                        }
                        "left" => entries[index].parent,
                        "right"
                            if entries[index].branch
                                && collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, false);
                            None
                        }
                        "right" if entries[index].branch => Some(index + 1),
                        "up" => collapsed
                            .with(|set| (0..index).rev().find(|&i| visible(&entries, i, set))),
                        "down" => collapsed.with(|set| {
                            (index + 1..entries.len()).find(|&i| visible(&entries, i, set))
                        }),
                        _ => None,
                    };
                    if let Some(target) = target {
                        controls[target].focus();
                    }
                },
            );
        }
    });
    let rows = entries
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, entry)| {
            let tree = entries.clone();
            let scope = scope.clone();
            let control = controls[index];
            let frame = frames[index];
            let fold = fold.clone();
            when(
                move || collapsed.with(|set| visible(&tree, index, set)),
                move || {
                    outline_row(
                        scope.clone(),
                        revision,
                        index,
                        entry.clone(),
                        active,
                        collapsed,
                        focused,
                        control,
                        frame,
                        fold.clone(),
                    )
                },
            )
        })
        .collect::<Vec<_>>();
    view()
        .relative()
        .px(px(5.0))
        .py(px(4.0))
        .gap(px(ROW_PITCH - ROW_HEIGHT))
        .children(rows)
        .child(
            viewport.selection.vertical(
                selection_motion::edge_bar()
                    .test_id("texzi.editor.outline.selection")
                    .left(px(5.0)),
            ),
        )
        .child(when(
            move || truncated,
            || description(crate::i18n::text("outline.showingTheFirst512Items")),
        ))
}

fn active_entry(entries: &[Entry], byte: usize) -> Option<usize> {
    entries
        .partition_point(|entry| entry.span.start <= byte)
        .checked_sub(1)
}

fn visible(entries: &[Entry], index: usize, collapsed: &BTreeSet<usize>) -> bool {
    nearest_visible(entries, index, collapsed) == index
}

fn nearest_visible(entries: &[Entry], mut visible: usize, collapsed: &BTreeSet<usize>) -> usize {
    let index = visible;
    let mut parent = entries[index].parent;
    while let Some(index) = parent {
        if collapsed.contains(&index) {
            visible = index;
        }
        parent = entries[index].parent;
    }
    visible
}

fn outline_row(
    scope: Scope,
    revision: u64,
    index: usize,
    entry: Entry,
    active: Memo<Option<usize>>,
    collapsed: Signal<BTreeSet<usize>>,
    focused: Signal<Option<usize>>,
    control: ElementRef,
    frame: Signal<Option<Bounds<Points>>>,
    fold: Rc<dyn Fn(usize, bool)>,
) -> impl IntoElement {
    let (swatch, label) = crate::origami::heading_tokens(entry.level);
    let row_hovered = signal(false);
    let selected = move || active.get() == Some(index);
    let ink = |token: &str, highlighted: bool| {
        color(
            if highlighted
                && nsh_core::element::tokens().number("workbench-high-contrast") == Some(1.0)
            {
                "selected-text"
            } else {
                token
            },
        )
    };
    let level = format!("H{}", entry.level);
    let title = if entry.title.is_empty() {
        crate::i18n::text("outline.untitledHeading").into()
    } else {
        entry.title.clone()
    };
    let name = format!("{level} {title}");
    let toggle_name = crate::i18n::format("outline.toggle", &[("title", &title)]);
    let tooltip = title.clone();
    view()
        .flex_row()
        .relative()
        .min_h(px(ROW_HEIGHT))
        .on_layout(move |b: &Bounds<Points>| frame.set(Some(*b)))
        .flex_shrink_0()
        .min_w(px(0.0))
        .items_start()
        .pl(px(4.0 + entry.depth.min(6) as f32 * 8.0))
        .rounded(px(6.0))
        .on_mouse_enter(move |_: &MouseEvent| row_hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| row_hovered.set(false))
        .text_color(move || ink(label, selected()))
        .style_when(selected, |v| v.bg(|| color("selected-bg")))
        .hover(move |style| {
            style
                .text_color(move || ink(label, true))
                .bg(move || color(if selected() { "selected-bg" } else { "pill-hover" }))
        })
        .child(when(
            move || entry.branch,
            move || {
                let fold = fold.clone();
                view()
                    .role(AccessibilityRole::Button)
                    .label(toggle_name.clone())
                    .accessibility_state(move || nsh_core::AccessibilityState {
                        expanded: Some(collapsed.with(|set| !set.contains(&index))),
                        ..Default::default()
                    })
                    .w(px(16.0))
                    .h(px(26.0))
                    .flex_shrink_0()
                    .focusable(true)
                    .items_center()
                    .justify_center()
                    .app_class(CONTROL_STATES)
                    .child(
                        view()
                            .w(px(16.))
                            .h(px(20.))
                            .items_center()
                            .justify_center()
                            .child(dynamic(move || {
                                shell_glyph(
                                    if collapsed.with(|set| set.contains(&index)) {
                                        "chevron-right"
                                    } else {
                                        "chevron-down"
                                    },
                                    12.,
                                )
                            })),
                    )
                    .on_press(move |_: &()| {
                        fold(index, !collapsed.with(|set| set.contains(&index)));
                        control.focus();
                    })
            },
        ))
        .child(when(
            move || !entry.branch,
            || view().w(px(16.0)).flex_shrink_0(),
        ))
        .child(
            view()
                .role(AccessibilityRole::Button)
                .element_ref(&control)
                .label(name)
                .accessibility_state(move || nsh_core::AccessibilityState {
                    selected: active.get() == Some(index),
                    ..Default::default()
                })
                .flex_1()
                .min_w(px(0.0))
                .py(px(match entry.level {
                    1 | 2 => 4.,
                    3 | 4 => 3.5,
                    _ => 3.,
                }))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .pr(px(4.0))
                .rounded(px(6.0))
                .app_class("focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring")
                .focusable(true)
                .child(
                    view()
                        .w(px(2.5))
                        .h(px(11.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(move || ink(swatch, selected() || row_hovered.get()))
                        .pointer_events(PointerEvents::None),
                )
                .child(
                    text(level)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_shrink_0(),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(20.0))
                        .number_of_lines(3)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(12.0))
                        .style_when(
                            move || active.get() == Some(index),
                            |v| v.font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .tooltip(nsh_base::tooltip().child(text(tooltip).max_w(px(340.0))))
                .on_focus(move |_: &()| focused.set(Some(index)))
                .on_blur(move |_: &()| {
                    if focused.get_untracked() == Some(index) {
                        focused.set(None);
                    }
                })
                .on_press(move |_: &()| {
                    jump(&scope, revision, &entry);
                }),
        )
}

fn jump(scope: &Scope, revision: u64, entry: &Entry) {
    let doc = &scope.doc;
    if !scope.visible(Kind::Outline) || !scope.activate() {
        return;
    }
    let motion = (os() == nsh_core::platform::Os::Windows)
        .then(|| doc.rich_reference.api::<RichEditorApi>())
        .flatten();
    let result = doc
        .gate
        .with_visible_projection(revision, |projection| {
            projection.nearest_rich_position(entry.content)
        })
        .flatten()
        .ok_or_else(|| crate::i18n::text("outline.noEditableTargetForThisHeading").to_owned())
        .and_then(|pos| {
            if motion.is_some() {
                doc.gate.select_outline_heading(revision, pos)
            } else {
                doc.gate.find_rich_select(revision, pos..pos)
            }
        });
    if result.is_err() {
        scope
            .shell
            .notice
            .set(crate::i18n::text("outline.headingChangedOrUnavailable").into());
        return;
    }
    doc.auxiliary.outline_hovered.set(false);
    doc.auxiliary.drawer.set(false);
    scope.focus_editor();
    if let Some(api) = motion {
        let Ok((_, epoch)) = doc.gate.selection_view().search_snapshot() else {
            return;
        };
        let Some(session) = doc.gate.visible_session() else {
            return;
        };
        let shell = Rc::downgrade(&scope.shell);
        let document = Rc::downgrade(doc);
        let second = scope.second;
        let typewriter = scope.shell.active_typewriter_generation();
        api.navigate_outline(move || {
            let (Some(shell), Some(doc)) = (shell.upgrade(), document.upgrade()) else {
                return false;
            };
            if !shell.owner.is_live()
                || shell.second_active.get() != second
                || !shell
                    .current()
                    .is_some_and(|active| Rc::ptr_eq(&active, &doc))
                || shell.modal.get()
                || doc.pending_mode.get().is_some()
                || doc.gate.busy()
                || shell
                    .active_typewriter_generation()
                    .is_some_and(|generation| Some(generation) != typewriter)
                || doc.gate.visible_session().as_ref() != Some(&session)
            {
                return false;
            }
            let view = doc.gate.selection_view();
            view.track();
            view.track_selection();
            view.search_snapshot().is_ok_and(|(snapshot, current)| {
                snapshot.revision.0 == revision && current == epoch
            })
        });
        return;
    }
    let owner = scope.shell.owner.clone();
    let scope = scope.clone();
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if scope.live()
                && scope.shell.second_active.get_untracked() == scope.second
                && scope.doc.displayed_rich()
                && let Some(api) = scope.doc.rich_reference.api::<RichEditorApi>()
            {
                api.reveal_primary_caret(Some(18.0));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    mod navigation_motion;

    use super::*;
    use crate::app_shell::reading_column_tests::inspect;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
        PointerType, PressEvent, ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
        element::{Environment, JsEvent, Root},
    };
    use std::collections::BTreeMap;

    thread_local! {
        static VIEWPORTS: Cell<Option<(u32, usize)>> = const { Cell::new(None) };
        static LEVELS: Cell<[u8; 2]> = const { Cell::new([1, 6]) };
        static LONG_OUTLINE: Cell<bool> = const { Cell::new(false) };
        static LONG_OUTLINE_DOC: Cell<Option<Rc<Document>>> = const { Cell::new(None) };
    }

    const LONG_HEADING: &str = "超长中英文混合标题 configure_origami_glass_backdrop_transparency_fallback 再检查显示边界和完整标题";

    #[component]
    fn AccessoryFixture() -> impl IntoElement {
        let shell = Shell::new();
        let markdown = shell.add_with_mode(
            NativeView::fixture("# 真实标题\n\n正文\n\n## 第二段\n\n内容\n"),
            Some("大纲.md".into()),
            Some(true),
        );
        let code = (0..220)
            .map(|n| format!("    let line_{n} = {n};\n"))
            .collect::<String>();
        let code = shell.unlisted_document(
            NativeView::fixture(&code),
            Some("缩略图.rs".into()),
            Some(false),
        );
        let code = shell.mount_split(&code, false).unwrap();
        let left = shell.clone();
        let right = shell.clone();
        let map_settings = shell.settings.clone();
        let block_settings = shell.settings.clone();
        let source = markdown.gate.clone();
        let map_view = code.reference;
        let outline_view = markdown.gate.clone();
        view()
            .size_full()
            .child(
                view().h(px(25.0)).flex_row().children([
                    nsh_base::button()
                        .accessibility_label("测试关闭缩略图")
                        .on_press(move |_: &()| {
                            assert!(map_settings.apply(
                                settings::MINIMAP_STYLE,
                                None,
                                Some("off".into())
                            ));
                        }),
                    nsh_base::button()
                        .accessibility_label("测试代码块")
                        .on_press(move |_: &()| {
                            assert!(block_settings.apply(
                                settings::MINIMAP_STYLE,
                                None,
                                Some("blocks".into())
                            ));
                        }),
                    nsh_base::button()
                        .accessibility_label("测试开启辅助区")
                        .on_press(move |_: &()| toggle(&left)),
                    nsh_base::button()
                        .accessibility_label("测试将辅助区移左")
                        .on_press(move |_: &()| {
                            assert!(right.settings.apply(
                                settings::MINIMAP,
                                None,
                                Some("left".into())
                            ));
                        }),
                    nsh_base::button()
                        .accessibility_label("测试切换 Markdown 纯文本")
                        .on_press(move |_: &()| source.to_source()),
                    nsh_base::button()
                        .accessibility_label("测试读取两组位置")
                        .on_press(move |_: &()| {
                            let code = map_view
                                .api::<EditorApi>()
                                .unwrap()
                                .visible_range()
                                .start
                                .line;
                            let outline =
                                outline_view.selection_view().snapshot().unwrap().selections;
                            VIEWPORTS.set(Some((code, outline.ranges[outline.primary].1)));
                        }),
                ]),
            )
            .child(super::super::groups(shell))
    }

    #[component]
    fn OutlineLayoutFixture() -> impl IntoElement {
        let shell = Shell::new();
        // Exercise all six levels unless a test supplies a narrower range.
        assert!(shell.settings.apply(
            settings::OUTLINE_RANGE,
            None,
            Some(serde_json::json!(LEVELS.replace([1, 6])))
        ));
        assert!(
            shell
                .settings
                .apply(settings::MINIMAP, None, Some("right".into()))
        );
        let mut source = format!(
            "# 第一章\n\n## 二\n\n### 三\n\n#### 四\n\n##### 五\n\n###### {LONG_HEADING}\n\n"
        );
        if LONG_OUTLINE.get() {
            for index in 1..=36 {
                source.push_str(&format!(
                    "# Chapter {index:02}\n\n正文占据各章若干行。\n\n另一段保持清晰。\n\n"
                ));
            }
        }
        let doc = shell.add_with_mode(
            NativeView::fixture(&source),
            Some("大纲.md".into()),
            Some(true),
        );
        if LONG_OUTLINE.get() {
            LONG_OUTLINE_DOC.set(Some(doc));
        }
        let prefs = shell.settings.clone();
        view()
            .size_full()
            .child(
                view().h(px(26.0)).flex_row().child(
                    nsh_base::button()
                        .accessibility_label("测试将大纲移左")
                        .on_press(move |_: &()| {
                            assert!(prefs.apply(settings::MINIMAP, None, Some("left".into())));
                        }),
                ),
            )
            .child(super::super::groups(shell))
    }

    const RESIZE: &str = "texzi.editor.outline.resize";

    #[derive(Default)]
    struct Mounted {
        keys: Option<std::sync::Arc<nsh_core::keymap::Keymap>>,
        handles: BTreeMap<NodeId, nsh_core::Accessibility>,
        labels: BTreeMap<NodeId, String>,
        anchors: BTreeMap<NodeId, String>,
        selected: BTreeSet<NodeId>,
        scrolls: BTreeMap<NodeId, Size<Points>>,
        scroll_requests: Vec<(NodeId, Points, bool)>,
        outline_requests: Vec<(NodeId, serde_json::Value)>,
        measures: Vec<NodeId>,
        parents: BTreeMap<NodeId, NodeId>,
        scroll_access: BTreeMap<NodeId, nsh_core::Accessibility>,
        text_events: Vec<(NodeId, &'static str)>,
        text_mounts: BTreeMap<NodeId, String>,
        inputs: BTreeSet<NodeId>,
        long_titles: BTreeSet<NodeId>,
    }

    impl Mounted {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..12 {
                core.run_component_tasks();
                core.run_frame(std::time::Instant::now());
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::Keymap(map) => self.keys = Some(map),
                            MountItem::ViewProps { id, props } => {
                                if let Some(access) = self.scroll_access.get_mut(&id) {
                                    *access = props.accessibility.clone();
                                }
                                if props.test_id.as_deref() == Some(RESIZE) {
                                    self.handles.insert(id, props.accessibility.clone());
                                }
                                if props.accessibility.state.selected {
                                    self.selected.insert(id);
                                } else {
                                    self.selected.remove(&id);
                                }
                                if let Some(label) = props.accessibility.label {
                                    self.labels.insert(id, label.to_string());
                                } else {
                                    self.labels.remove(&id);
                                }
                                if let Some(anchor) = props.test_id {
                                    self.anchors.insert(id, anchor.to_string());
                                } else {
                                    self.anchors.remove(&id);
                                }
                            }
                            MountItem::AccessibilityLabel { id, label } => {
                                if let Some(label) = label {
                                    self.labels.insert(id, label.to_string());
                                } else {
                                    self.labels.remove(&id);
                                }
                            }
                            MountItem::Create {
                                id,
                                kind: nsh_core::ViewKind::Input,
                            } => {
                                self.inputs.insert(id);
                            }
                            MountItem::Create {
                                id,
                                kind: nsh_core::ViewKind::Text,
                            } => {
                                self.text_events.push((id, "create"));
                            }
                            MountItem::Create {
                                id,
                                kind: nsh_core::ViewKind::Scroll,
                            } => {
                                self.scroll_access.insert(id, Default::default());
                            }
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                                self.text_events.push((id, "remove"));
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.scroll_access.remove(&id);
                                self.text_events.push((id, "delete"));
                                self.inputs.remove(&id);
                                self.handles.remove(&id);
                                self.labels.remove(&id);
                                self.anchors.remove(&id);
                                self.selected.remove(&id);
                                self.scrolls.remove(&id);
                                self.long_titles.remove(&id);
                            }
                            MountItem::ScrollContent { id, size } => {
                                self.scrolls.insert(id, size);
                            }
                            MountItem::Command {
                                id,
                                command: nsh_core::Command::ScrollTo { y, animated, .. },
                            } => self.scroll_requests.push((id, y, animated)),
                            MountItem::Command {
                                id,
                                command: nsh_core::Command::Native { name, args },
                            } if name.as_ref() == "texziOutlineScroll" => {
                                self.outline_requests.push((id, args))
                            }
                            MountItem::Command {
                                id,
                                command: nsh_core::Command::Native { name, args },
                            } if name.as_ref() == "texziOutlineMeasure" => {
                                assert!(args.is_null());
                                self.text_events.push((id, "measure"));
                                self.measures.push(id);
                            }
                            MountItem::Text { id, text, .. } if text.text == LONG_HEADING => {
                                self.long_titles.insert(id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.text_events.push((id, "text"));
                                self.text_mounts.insert(id, text.visible_text().to_string());
                            }
                            _ => {}
                        }
                    }
                }
                let mut events = Vec::new();
                core.take_events(&mut events);
                for event in events {
                    match event {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => core.component_layout(host, id, &listener, frame),
                        JsEvent::Event(
                            id,
                            kind @ (EventKind::Layout | EventKind::TextLayout),
                            payload,
                        ) => {
                            if matches!(kind, EventKind::TextLayout) {
                                self.text_events.push((id, "layout"));
                            }
                            core.component_event(id, kind, &payload);
                        }
                        _ => {}
                    }
                }
            }
            self.labels.retain(|id, _| core.measure(*id).is_some());
            self.anchors.retain(|id, _| core.measure(*id).is_some());
        }

        fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
            let node = self
                .labels
                .iter()
                .find_map(|(&id, name)| (name == label).then_some(id))
                .unwrap();
            self.press_node(core, node);
        }

        fn press_node(&mut self, core: &mut Core<ApproxTextEngine>, node: NodeId) {
            let target = core.measure(node).unwrap();
            let position = Point::new(
                target.frame.size.width * 0.5,
                target.frame.size.height * 0.5,
            );
            assert!(core.component_event(
                node,
                EventKind::Press,
                &EventPayload::Press(PressEvent {
                    position,
                    page_position: target.page + position,
                    modifiers: Default::default(),
                    clicks: 1,
                })
            ));
            self.settle(core);
        }

        fn scroll_prose(&mut self, core: &mut Core<ApproxTextEngine>, editor: NodeId, y: Points) {
            let size = core.measure(editor).unwrap().frame.size;
            let content = self.scrolls[&editor];
            let offset = point(px(0.0), y);
            assert!(y + size.height <= content.height);
            core.set_scroll_offset(editor, offset, 0);
            assert!(core.component_event(
                editor,
                EventKind::Scroll,
                &EventPayload::Map(vec![
                    ("offset", PayloadValue::Point(offset)),
                    ("contentSize", PayloadValue::Size(content)),
                    ("size", PayloadValue::Size(size)),
                ]),
            ));
            self.settle(core);
        }

        fn wait_for_label(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !self.labels.values().any(|name| name == label) {
                assert!(std::time::Instant::now() < deadline, "missing {label:?}");
                self.settle(core);
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn count(&self, anchor: &str) -> usize {
            self.anchors.values().filter(|name| *name == anchor).count()
        }

        fn anchor(&self, tag: &str) -> NodeId {
            self.anchors
                .iter()
                .find_map(|(&id, value)| (value == tag).then_some(id))
                .unwrap()
        }

        fn check_width(&self, core: &Core<ApproxTextEngine>, expected: f32) {
            let handle = &self.handles[&self.anchor(RESIZE)];
            assert_eq!(handle.role, AccessibilityRole::Adjustable);
            let value = handle.value.as_ref().expect("adjustable width in DIP");
            assert_eq!(
                (value.min, value.max, value.now),
                (Some(180.0), Some(340.0), Some(expected))
            );
            assert_eq!(
                self.widths(core, "texzi.editor.accessory.surface"),
                [expected]
            );
        }

        fn adjust_width(&mut self, core: &mut Core<ApproxTextEngine>, action: &str, expected: f32) {
            let handle = self.anchor(RESIZE);
            assert!(
                self.handles[&handle]
                    .actions
                    .iter()
                    .any(|a| a.name.as_ref() == action)
            );
            assert!(core.component_event(
                handle,
                EventKind::AccessibilityAction,
                &EventPayload::Map(vec![("actionName", PayloadValue::Str(action.into()))]),
            ));
            self.settle(core);
            self.check_width(core, expected);
        }

        fn drag_outline(&mut self, core: &mut Core<ApproxTextEngine>, delta: f32) {
            let handle = self.anchor("texzi.editor.outline.resize");
            let grip = core.measure(handle).unwrap();
            assert_eq!(grip.frame.size.width, px(6.0));
            let start = grip.page + point(px(3.0), px(20.0));
            for (phase, timestamp) in [
                (TouchPhase::Start, 0.0),
                (TouchPhase::Move, 16.0),
                (TouchPhase::End, 32.0),
            ] {
                let page = if phase == TouchPhase::Start {
                    start
                } else {
                    start + point(px(delta), px(0.0))
                };
                core.component_event(
                    ROOT_ID,
                    EventKind::Touch,
                    &EventPayload::Touch(Box::new(TouchEvent {
                        phase,
                        timestamp,
                        points: vec![TouchPoint {
                            id: 1,
                            target: handle,
                            path: vec![handle],
                            page,
                            location: page,
                            changed: true,
                            pointer_type: PointerType::Mouse,
                            pressure: 0.5,
                            tilt_x: 0.0,
                            tilt_y: 0.0,
                        }],
                        modifiers: Default::default(),
                        activated: None,
                    })),
                );
                self.settle(core);
            }
        }

        fn left_edges(&self, core: &Core<ApproxTextEngine>, anchor: &str) -> Vec<f32> {
            let mut edges = self
                .anchors
                .iter()
                .filter_map(|(&id, name)| {
                    (name == anchor).then(|| core.measure(id).unwrap().page.x.0)
                })
                .collect::<Vec<_>>();
            edges.sort_by(f32::total_cmp);
            edges
        }

        fn widths(&self, core: &Core<ApproxTextEngine>, anchor: &str) -> Vec<f32> {
            self.anchors
                .iter()
                .filter_map(|(&id, name)| {
                    (name == anchor).then(|| core.measure(id).unwrap().frame.size.width.0)
                })
                .collect()
        }
    }

    thread_local! {
        static SPLIT_DOCS: Cell<Option<[Rc<Document>; 2]>> = const { Cell::new(None) };
    }

    #[component]
    fn SplitOutlineFixture() -> impl IntoElement {
        let shell = Shell::new();
        assert!(
            shell
                .settings
                .apply(settings::MINIMAP, None, Some("right".into()))
        );
        let left = shell.add_with_mode(
            NativeView::fixture("# Shared\n\nBody\n\n## Next\n"),
            Some("shared.md".into()),
            Some(true),
        );
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        assert!(left.displayed_rich() && right.displayed_rich());
        SPLIT_DOCS.set(Some([left, right]));
        super::super::groups(shell)
    }

    #[test]
    fn split_rich_scrolls_address_each_view_of_the_same_document() {
        const PRIMARY: &str = "rich-editor-document-scroll";
        const SECONDARY: &str = "rich-editor-document-scroll.secondary";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let window = size(px(1100.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<SplitOutlineFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        let docs = SPLIT_DOCS.take().unwrap();
        assert_eq!(docs[0].id, docs[1].id);
        assert_eq!((mounted.count(PRIMARY), mounted.count(SECONDARY)), (1, 1));
        let left = core.measure(mounted.anchor(PRIMARY)).unwrap();
        let right = core.measure(mounted.anchor(SECONDARY)).unwrap();
        assert!(
            left.page.x < right.page.x
                && left.frame.size.width.0 > 0.0
                && right.frame.size.width.0 > 0.0
        );
    }

    #[test]
    fn split_rich_outline_rulers_address_each_view_of_the_same_document() {
        const PRIMARY: &str = "texzi.editor.outline.ruler";
        const SECONDARY: &str = "texzi.editor.outline.ruler.secondary";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let window = size(px(1100.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<SplitOutlineFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        let docs = SPLIT_DOCS.take().unwrap();
        assert_eq!(docs[0].id, docs[1].id);
        let snapshot = |core: &mut Core<ApproxTextEngine>| {
            let docs = docs.clone();
            inspect(core, move || {
                docs.map(|doc| {
                    let body = doc.source.snapshot().unwrap();
                    let selection = doc.gate.selection_view().snapshot().unwrap().selections;
                    let scroll = doc
                        .rich_reference
                        .api::<RichEditorApi>()
                        .unwrap()
                        .scroll_top();
                    (body.revision, body.rope.to_string(), selection, scroll)
                })
            })
        };
        let before = snapshot(&mut core);
        assert_eq!(mounted.count(SURFACE), 0);
        assert_eq!(mounted.count(RESIZE), 0);
        assert_eq!((mounted.count(PRIMARY), mounted.count(SECONDARY)), (1, 1));
        for (second, tag) in [(true, SECONDARY), (false, PRIMARY)] {
            let node = mounted.anchor(tag);
            assert_eq!(mounted.labels[&node], "文档大纲");
            let ruler = core.measure(node).unwrap();
            assert_eq!(ruler.page.x > window.width * 0.5, second);
            mounted.press_node(&mut core, node);
            assert_eq!(mounted.count(SURFACE), 1);
            let card = core.measure(mounted.anchor(SURFACE)).unwrap();
            assert_eq!(card.page.x > window.width * 0.5, second);
            assert_eq!(snapshot(&mut core), before);
            assert_eq!(mounted.count(RESIZE), 0);
        }
        core.set_viewport(size(px(960.0), px(420.0)));
        mounted.settle(&mut core);
        assert_eq!((mounted.count(PRIMARY), mounted.count(SECONDARY)), (1, 1));
        assert_eq!(mounted.count(RESIZE), 0);
    }

    #[test]
    fn mounted_accessories_follow_each_group_and_dock_preference() {
        const GROUP: &str = "texzi.editor.accessory.group";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        const TRIGGER: &str = "texzi.editor.accessory.trigger";
        const RULER: &str = "texzi.editor.outline.ruler";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let wide = Size::new(px(1500.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: wide,
            ..Default::default()
        });
        core.mount_root(&Root::new::<AccessoryFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        assert_eq!(mounted.count(GROUP), 2);
        assert_eq!(mounted.count(SURFACE), 1, "new code files default to lines");
        assert!(mounted.labels.values().any(|name| name == "缩略图滚动位置"));
        assert_eq!(mounted.count(TRIGGER), 0);
        assert_eq!(mounted.count(RULER), 0);

        let before = mounted.widths(&core, "texzi.editor.reading-column");
        mounted.press(&mut core, "测试关闭缩略图");
        assert_eq!(mounted.count(SURFACE), 0);
        assert_eq!(mounted.count(TRIGGER), 0);
        let off = mounted.widths(&core, "texzi.editor.reading-column");
        assert!(off[1] > before[1], "off must release the code strip");
        mounted.press(&mut core, "测试代码块");
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(mounted.widths(&core, "texzi.editor.reading-column"), before);
        assert_eq!(mounted.count(RULER), 0);
        mounted.press(&mut core, "测试开启辅助区");
        let groups = mounted.left_edges(&core, GROUP);
        let panels = mounted.left_edges(&core, SURFACE);
        assert_eq!(panels.len(), 2);
        assert!(
            groups
                .iter()
                .zip(panels)
                .all(|(&group, panel)| panel > group)
        );
        mounted.press(&mut core, "测试将辅助区移左");
        let panels = mounted.left_edges(&core, SURFACE);
        assert!(panels[0] > groups[0], "split Outline stays on the right");
        assert_eq!(panels[1], groups[1], "code Minimap follows the preference");
        assert_eq!(mounted.widths(&core, RULER), [40.0]);
        assert_eq!(mounted.count(RESIZE), 0);
        assert!(mounted.labels.values().any(|name| name == "缩略图滚动位置"));
        mounted.press(&mut core, "测试读取两组位置");
        let (old_top, outline_head) = VIEWPORTS.take().unwrap();
        mounted.press(&mut core, "缩略图滚动位置");
        mounted.press(&mut core, "测试读取两组位置");
        let (new_top, new_outline_head) = VIEWPORTS.take().unwrap();
        assert!(new_top > old_top + 60, "代码实际滚动 {old_top}→{new_top}");
        assert_eq!(outline_head, new_outline_head);
        assert_eq!(
            mounted.count(SURFACE),
            1,
            "the code pane closed the outline drawer"
        );
        mounted.press(&mut core, "文档大纲");
        assert_eq!(mounted.count(SURFACE), 2);
        mounted.wait_for_label(&mut core, "H2 第二段");
        mounted.press(&mut core, "H2 第二段");
        mounted.press(&mut core, "测试读取两组位置");
        let (after_jump, heading_byte) = VIEWPORTS.take().unwrap();
        assert_eq!(new_top, after_jump);
        assert_eq!(heading_byte, "# 真实标题\n\n正文\n\n## ".len());

        core.set_viewport(Size::new(px(335.0), px(420.0)));
        mounted.settle(&mut core);
        let narrow_groups = mounted.widths(&core, GROUP);
        assert_eq!(narrow_groups.len(), 2, "{narrow_groups:?}");
        assert!(
            narrow_groups
                .iter()
                .all(|&width| width > 0.0 && width < 220.0),
            "{narrow_groups:?}"
        );
        assert_eq!(mounted.count(SURFACE), 0, "at widths {narrow_groups:?}");
        assert_eq!(mounted.widths(&core, TRIGGER), [26.0]);
        assert_eq!(mounted.widths(&core, RULER), [40.0]);
        assert!(
            !mounted
                .labels
                .values()
                .any(|name| name == "收起编辑器辅助区")
        );
        let reading_widths = mounted.widths(&core, "texzi.editor.reading-column");
        mounted.press(&mut core, "文档大纲");
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(
            mounted.count(TRIGGER),
            1,
            "leave the code group's trigger alone"
        );
        let narrow_group = *mounted.left_edges(&core, GROUP).first().unwrap();
        let outline = core.measure(mounted.anchor(SURFACE)).unwrap();
        assert!(outline.page.x.0 >= narrow_group);
        assert!(outline.page.x.0 + outline.frame.size.width.0 <= narrow_group + narrow_groups[0]);
        assert_eq!(
            mounted.widths(&core, "texzi.editor.reading-column"),
            reading_widths
        );
        mounted.press(&mut core, "收起编辑器辅助区");
        assert_eq!(mounted.count(SURFACE), 0);
        assert_eq!(mounted.widths(&core, TRIGGER), [26.0]);
        assert_eq!(mounted.widths(&core, RULER), [40.0]);

        core.set_viewport(wide);
        mounted.settle(&mut core);
        mounted.press(&mut core, "测试切换 Markdown 纯文本");
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(mounted.left_edges(&core, SURFACE), [groups[1]]);
        assert_eq!(mounted.count(RULER), 0, "source has no Markdown Outline");
    }

    #[test]
    fn outline_level_keyboard_changes_h2_to_h4_and_single_level_has_no_thumb() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for range in [[2, 4], [3, 3]] {
            LEVELS.set(range);
            let window = size(px(1030.), px(420.));
            let mut core = Core::new(ApproxTextEngine, window);
            core.set_tokens(crate::origami::initial_tokens());
            core.set_environment(Environment {
                os: nsh_core::platform::Os::Windows,
                window,
                ..Default::default()
            });
            core.mount_root(&Root::new::<OutlineLayoutFixture>(|| ()));
            let mut mounted = Mounted::default();
            mounted.wait_for_label(&mut core, "H3 三");
            let thumb = mounted
                .labels
                .iter()
                .find_map(|(&id, name)| (name == "展开至层级").then_some(id));
            let visible = |m: &Mounted, label: &str| m.labels.values().any(|s| s == label);
            assert!(!visible(&mounted, "H5 五"));
            if range == [3, 3] {
                assert!(thumb.is_none());
                assert!(!visible(&mounted, "H2 二") && !visible(&mounted, "H4 四"));
                continue;
            }
            let thumb = thumb.unwrap();
            assert!(visible(&mounted, "H2 二") && visible(&mounted, "H4 四"));
            assert!(core.component_event(thumb, EventKind::Focus, &EventPayload::None));
            mounted.settle(&mut core);
            for (key, hi) in [("left", 3), ("left", 2), ("right", 3), ("right", 4)] {
                let stroke = nsh_core::keymap::Keystroke::parse_with(key, false).unwrap();
                let binding = mounted
                    .keys
                    .as_ref()
                    .unwrap()
                    .find(stroke, false, false)
                    .fired()
                    .unwrap();
                assert!(core.component_event(
                    ROOT_ID,
                    EventKind::KeyCommand,
                    &EventPayload::Value(PayloadValue::Number(binding as f64))
                ));
                mounted.settle(&mut core);
                assert!(visible(&mounted, "H2 二"));
                assert_eq!(visible(&mounted, "H3 三"), hi >= 3);
                assert_eq!(visible(&mounted, "H4 四"), hi >= 4);
            }
        }
    }

    fn check_level_swatch(core: &Core<ApproxTextEngine>, mounted: &Mounted) {
        let (&button, _) = mounted
            .labels
            .iter()
            .find(|(_, label)| label.as_str() == "H1 第一章")
            .unwrap();
        let swatches = mounted
            .parents
            .iter()
            .filter(|&(_, &parent)| parent == button)
            .filter_map(|(&child, _)| core.measure(child))
            .filter(|m| {
                (m.frame.size.width.0 - 2.5).abs() <= 0.5 && m.frame.size.height == px(11.0)
            })
            .count();
        assert_eq!(swatches, 1);
    }

    #[test]
    fn outline_folds_below_600_and_returns_without_overflow_at_335_in_high_contrast() {
        const GROUP: &str = "texzi.editor.accessory.group";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        LONG_OUTLINE.set(false);
        let wide = size(px(1030.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, wide);
        let mut tokens = crate::origami::initial_tokens();
        tokens.set_number("workbench-high-contrast", 1.0);
        tokens.set_number("workbench-border", 1.5);
        tokens.set_number("shell-border", 1.5);
        core.set_tokens(tokens);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: wide,
            ..Default::default()
        });
        core.mount_root(&Root::new::<OutlineLayoutFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.wait_for_label(&mut core, "H1 第一章");
        for (width, shown) in [(1030.0, 1), (599.0, 0), (1030.0, 1), (335.0, 0)] {
            core.set_viewport(size(px(width), px(420.0)));
            mounted.settle(&mut core);
            assert_eq!(mounted.count(SURFACE), shown, "window width {width}");
        }
        mounted.press(&mut core, "文档大纲");
        let group = core.measure(mounted.anchor(GROUP)).unwrap();
        let (left, right) = (group.page.x.0, group.page.x.0 + group.frame.size.width.0);
        assert!(right <= 335.0);
        let panel = mounted.anchor(SURFACE);
        let mut inside = 0;
        for &id in mounted.parents.keys() {
            let mut at = Some(id);
            while at.is_some_and(|id| id != panel) {
                at = at.and_then(|id| mounted.parents.get(&id).copied());
            }
            let Some(rect) = at.and_then(|_| core.measure(id)) else {
                continue;
            };
            inside += 1;
            let (start, end) = (rect.page.x.0, rect.page.x.0 + rect.frame.size.width.0);
            assert!(start >= left - 0.5 && end <= right + 0.5, "{rect:?}");
        }
        assert!(inside > 10, "measured {inside} nodes");
        core.set_viewport(wide);
        mounted.settle(&mut core);
        assert_eq!(mounted.count(SURFACE), 1);
    }

    #[test]
    fn floating_outline_fits_short_content_and_uses_a_non_reflowing_ruler_when_narrow() {
        const GROUP: &str = "texzi.editor.accessory.group";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        const SCROLL: &str = "texzi.editor.outline.scroll";
        const RULER: &str = "texzi.editor.outline.ruler";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        LONG_OUTLINE.set(false);
        let wide = size(px(1030.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: wide,
            ..Default::default()
        });
        core.mount_root(&Root::new::<OutlineLayoutFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.wait_for_label(&mut core, &format!("H6 {LONG_HEADING}"));
        let thumb = mounted
            .labels
            .iter()
            .find_map(|(&id, name)| (name == "展开至层级").then_some(id))
            .expect("outline depth slider");
        let handle = core.measure(thumb).unwrap();
        assert!(handle.frame.size.width.0 >= 14. && handle.frame.size.height.0 >= 14.);
        let rail = core.measure(mounted.parents[&thumb]).unwrap();
        assert!(rail.frame.size.width.0 > 60. && rail.frame.size.height.0 >= 4.);
        for (action, expanded) in [("decrement", false), ("increment", true)] {
            assert!(core.component_event(
                thumb,
                EventKind::AccessibilityAction,
                &EventPayload::Map(vec![("actionName", PayloadValue::Str(action.into()))])
            ));
            mounted.settle(&mut core);
            assert_eq!(
                mounted
                    .labels
                    .values()
                    .any(|name| name == &format!("H6 {LONG_HEADING}")),
                expanded
            );
            assert!(mounted.labels.values().any(|name| name == "H5 五"));
        }
        check_level_swatch(&core, &mounted);
        let group = core.measure(mounted.anchor(GROUP)).unwrap();
        let panel = core.measure(mounted.anchor(SURFACE)).unwrap();
        let scroller = mounted.anchor(SCROLL);
        let scroll_height = core.measure(scroller).unwrap().frame.size.height.0;
        assert_eq!(panel.frame.size.width.0, 234.0);
        assert_eq!(panel.page.y.0 - group.page.y.0, 14.0);
        assert!(
            panel.frame.size.height.0 < group.frame.size.height.0 - 28.0,
            "{panel:?}, {group:?} content={:?}",
            mounted.scrolls[&scroller]
        );
        assert!((mounted.scrolls[&scroller].height.0 - scroll_height).abs() <= 1.0);
        let right = |rect: nsh_core::element::Measurement| rect.page.x.0 + rect.frame.size.width.0;
        assert!(mounted.long_titles.iter().any(|&id| {
            core.measure(id).is_some_and(|title| {
                title.page.x.0 > panel.page.x.0 && right(title) <= right(panel)
            })
        }));
        mounted.press(&mut core, "折叠或展开 第一章");
        let collapsed = core.measure(mounted.anchor(SURFACE)).unwrap();
        assert!(collapsed.frame.size.height.0 + 100.0 < panel.frame.size.height.0);
        mounted.press(&mut core, "折叠或展开 第一章");

        mounted.check_width(&core, 234.0);
        mounted.adjust_width(&mut core, "increment", 242.0);
        mounted.adjust_width(&mut core, "decrement", 234.0);
        mounted.drag_outline(&mut core, -250.0);
        mounted.check_width(&core, 340.0);
        mounted.adjust_width(&mut core, "increment", 340.0);
        mounted.press(&mut core, "测试将大纲移左");
        assert!(mounted.left_edges(&core, SURFACE)[0] < panel.page.x.0);
        mounted.drag_outline(&mut core, -250.0);
        mounted.check_width(&core, 180.0);
        mounted.adjust_width(&mut core, "decrement", 180.0);
        mounted.adjust_width(&mut core, "increment", 188.0);
        mounted.adjust_width(&mut core, "decrement", 180.0);

        core.set_viewport(size(px(540.0), px(420.0)));
        mounted.settle(&mut core);
        assert_eq!(mounted.count(SURFACE), 0);
        assert_eq!(mounted.widths(&core, RULER), [40.0]);
        let group = core.measure(mounted.anchor(GROUP)).unwrap();
        let ruler = core.measure(mounted.anchor(RULER)).unwrap();
        assert!((right(group) - right(ruler)).abs() <= 1.0);
        let reading = mounted.widths(&core, "texzi.editor.reading-column");
        assert!(core.component_event(
            mounted.anchor(RULER),
            EventKind::MouseEnter,
            &EventPayload::Mouse(MouseEvent::default())
        ));
        mounted.settle(&mut core);
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(mounted.count(RESIZE), 0);
        check_level_swatch(&core, &mounted);
        assert_eq!(
            mounted.widths(&core, "texzi.editor.reading-column"),
            reading
        );
        assert!(core.component_event(
            mounted.anchor("texzi.editor.outline.dock"),
            EventKind::MouseLeave,
            &EventPayload::Mouse(MouseEvent::default())
        ));
        mounted.settle(&mut core);
        assert_eq!(mounted.count(SURFACE), 0);
        core.set_viewport(size(px(500.0), px(420.0)));
        mounted.settle(&mut core);
        assert_eq!(mounted.widths(&core, RULER), [40.0]);
        assert_eq!(mounted.count(RESIZE), 0);
    }

    #[test]
    fn long_floating_outline_caps_its_viewport_scrolls_and_follows_the_document() {
        const GROUP: &str = "texzi.editor.accessory.group";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        const SCROLL: &str = "texzi.editor.outline.scroll";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        LONG_OUTLINE.set(true);
        let wide = size(px(1100.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: wide,
            ..Default::default()
        });
        core.mount_root(&Root::new::<OutlineLayoutFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.wait_for_label(&mut core, "H1 第一章");
        let doc = LONG_OUTLINE_DOC.take().unwrap();
        LONG_OUTLINE.set(false);
        assert!(mounted.selected.iter().any(|id| {
            mounted
                .labels
                .get(id)
                .is_some_and(|label| label == "H1 第一章")
        }));
        let group = core.measure(mounted.anchor(GROUP)).unwrap();
        let outline = core.measure(mounted.anchor(SURFACE)).unwrap();
        assert!((group.frame.size.height.0 - outline.frame.size.height.0 - 28.0).abs() <= 1.0);
        let scroller = mounted.anchor(SCROLL);
        let viewport = core.measure(scroller).unwrap();
        let content = mounted.scrolls[&scroller];
        assert!(content.height.0 > viewport.frame.size.height.0 + 100.0);
        let outline_max = content.height - viewport.frame.size.height;
        // The platform only mounts rows near the outline's viewport.
        core.set_scroll_offset(scroller, point(px(0.0), outline_max), 0);
        mounted.wait_for_label(&mut core, "H1 Chapter 36");
        let last = mounted
            .labels
            .iter()
            .find_map(|(&id, label)| (label == "H1 Chapter 36").then_some(id))
            .unwrap();
        let tail = core.measure(last).unwrap();
        assert!(tail.page.y >= viewport.page.y);
        assert!(
            tail.page.y.0 + tail.frame.size.height.0
                <= viewport.page.y.0 + viewport.frame.size.height.0 + 1.0
        );
        let nudge = px(56.0);
        core.set_scroll_offset(scroller, point(px(0.0), outline_max - nudge), 0);
        mounted.settle(&mut core);
        assert!((core.measure(last).unwrap().page.y.0 - tail.page.y.0 - nudge.0).abs() <= 1.0);

        core.set_scroll_offset(scroller, point(px(0.0), px(0.0)), 0);
        mounted.settle(&mut core);
        let (original, selection) = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                (
                    doc.source.snapshot().unwrap(),
                    doc.gate.selection_view().snapshot().unwrap().selections,
                )
            }
        });
        let editor = mounted.anchor("rich-editor-document-scroll");
        let prose_y = px(1100.0);
        mounted.scroll_prose(&mut core, editor, prose_y);
        let (rich_position, source_byte) = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                assert_eq!(api.scroll_top(), prose_y.0, "rich scroll feedback");
                assert!(
                    api.viewport_caret_top().is_none(),
                    "caret should be offscreen"
                );
                let anchor = api.reading_anchor().expect("visible prose reading anchor");
                let position = anchor.position();
                let byte = doc
                    .gate
                    .with_visible_projection(original.revision, |projection| {
                        projection.source_position(position)
                    })
                    .flatten()
                    .unwrap_or_else(|| panic!("no visible projection at rich position {position}"));
                (position, byte)
            }
        });
        let (entries, _) = extract(&original.rope.to_string()).unwrap();
        let entry = &entries[active_entry(&entries, source_byte).expect("outline heading")];
        assert_eq!(entry.level, 1);
        assert!(entry.title.starts_with("Chapter "));
        let label = format!("H1 {}", entry.title);

        // Only feed back the actual ScrollTo command. Never hunt for a row
        // by setting a test-chosen outline offset.
        let &(_, offset, animated) = mounted
            .scroll_requests
            .iter()
            .rev()
            .find(|(node, ..)| *node == scroller)
            .expect("auto reveal");
        assert!(!animated && offset > px(0.) && offset <= outline_max);
        mounted.scroll_prose(&mut core, scroller, offset);
        mounted.wait_for_label(&mut core, &label);
        let row = mounted
            .labels
            .iter()
            .find_map(|(&id, name)| (name == &label).then_some(id))
            .unwrap();
        let bounds = core.measure(row).unwrap();
        assert!(bounds.page.y >= viewport.page.y);
        assert!(
            bounds.page.y + bounds.frame.size.height
                <= viewport.page.y + viewport.frame.size.height + px(1.)
        );
        let requests = mounted.scroll_requests.len();
        mounted.scroll_prose(&mut core, editor, prose_y);
        assert_eq!(mounted.scroll_requests.len(), requests);
        assert!(
            mounted.selected.contains(&row),
            "{label} at source byte {source_byte} was not selected, selected labels: {:?}",
            mounted
                .selected
                .iter()
                .filter_map(|id| mounted.labels.get(id))
                .collect::<Vec<_>>()
        );
        inspect(&mut core, move || {
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            assert_eq!(api.scroll_top(), prose_y.0);
            assert_eq!(api.reading_anchor().unwrap().position(), rich_position);
            assert_eq!(
                doc.gate.selection_view().snapshot().unwrap().selections,
                selection
            );
            let after = doc.source.snapshot().unwrap();
            assert_eq!(after.revision, original.revision);
            assert_eq!(after.rope.to_string(), original.rope.to_string());
        });

        mounted.scroll_prose(&mut core, editor, px(0.0));
        let &(_, up, animated) = mounted
            .scroll_requests
            .iter()
            .rev()
            .find(|(id, ..)| *id == scroller)
            .unwrap();
        assert!(!animated && up < offset);
        mounted.scroll_prose(&mut core, scroller, up);
        assert_eq!(mounted.anchor("rich-editor-document-scroll"), editor);
        assert!(mounted.selected.iter().any(|id| {
            mounted
                .labels
                .get(id)
                .is_some_and(|label| label == "H1 第一章")
        }));
    }

    #[test]
    fn one_outline_bar_lies_on_the_active_heading() {
        use nsh_core::time::Clock;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let clock = Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        LONG_OUTLINE.set(true);
        let mut m = selection_motion::tests::Mounted::new(
            &Root::new::<OutlineLayoutFixture>(|| ()),
            &clock,
            false,
            "texzi.editor.outline.selection",
        );
        let doc = LONG_OUTLINE_DOC.take().unwrap();
        LONG_OUTLINE.set(false);
        let find = |m: &selection_motion::tests::Mounted, name: &str| {
            m.labels
                .iter()
                .find_map(|(&id, label)| (label == name).then_some(id))
        };
        for _ in 0..400 {
            m.frame(16);
            if find(&m, "H1 第一章").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (0..8).for_each(|_| m.frame(16));
        let first = find(&m, "H1 第一章").expect("the outline is ready");
        // The row starts 4 DIP into the list, the bar 4 DIP into the row.
        assert_eq!(m.bar(), (8.0, 1.0));
        let next = m
            .labels
            .iter()
            .filter(|(id, label)| {
                label.starts_with("H1 Chapter ") && m.core.measure(**id).is_some()
            })
            .min_by_key(|(id, _)| m.core.measure(**id).unwrap().page.y.0 as i32)
            .map(|(&id, label)| (id, label["H1 ".len()..].to_owned()))
            .unwrap();
        let distance =
            m.core.measure(next.0).unwrap().page.y.0 - m.core.measure(first).unwrap().page.y.0;
        m.act(move || {
            let text = doc.source.snapshot().unwrap().rope.to_string();
            let byte = text.find(&next.1).unwrap();
            let caret = doc
                .gate
                .with_visible_projection(doc.source.snapshot().unwrap().revision, |projection| {
                    projection.nearest_rich_position(byte)
                })
                .flatten()
                .unwrap();
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            api.set_selection(caret as u32, caret as u32);
        });
        (0..32).for_each(|_| m.frame(16));
        assert_eq!(m.bar(), (8.0 + distance, 1.0));
    }

    #[test]
    fn minimal_outline_reveal_respects_wrapped_rows_and_manual_scroll() {
        assert_eq!(reveal_offset(100., 80., 100., 26.), None);
        assert_eq!(reveal_offset(100., 80., 114., 66.), None);
        assert_eq!(reveal_offset(100., 80., 115., 66.), Some(101.));
        assert_eq!(reveal_offset(100., 80., 99., 26.), Some(99.));
        assert_eq!(reveal_offset(100., 10., 121., 66.), Some(121.));
    }
    #[test]
    fn typing_in_one_section_does_not_follow_transient_missing_caret_geometry() {
        let text = "# 功能\n\n说明\n\n# bug\n\n- 输入abc";
        let (entries, _) = extract(text).unwrap();
        let mut follow = OutlineFollow::default();
        let mut selected = |revision, head, top, visible| {
            let reading = follow.follows_scroll(revision, Some(head), top, visible);
            active_entry(&entries, if reading { 0 } else { head })
        };
        let end = text.len();
        assert_eq!(selected(1, end, 40., true), Some(1));
        // Preedit, commits, a Latin character, undo, and a late layout.
        for (rev, head) in [(1, end), (2, end + 3), (3, end + 4), (4, end + 3)] {
            assert_eq!(selected(rev, head, 40., false), Some(1));
            assert_eq!(selected(rev, head, 40., true), Some(1));
        }
        assert_eq!(selected(4, end + 3, 0., false), Some(0));
        assert_eq!(selected(4, end + 3, 0., false), Some(0));
        assert_eq!(selected(4, end, 0., false), Some(1));
        assert_eq!(selected(4, 3, 0., false), Some(0));
    }

    #[test]
    fn heading_window_reparents_and_preserves_numbering_and_source() {
        let source =
            "# A\n\n## B\n\n#### C\n\n### C\n\n#### D\n\n# E\n\n### F\n\n####### literal\n";
        let (entries, _) = extract(source).unwrap();
        let rows = visible_levels(&entries, (2, 4), true);
        assert_eq!(
            rows.iter()
                .map(|e| (e.title.as_str(), e.parent, e.branch))
                .collect::<Vec<_>>(),
            [
                ("1.1  B", None, true),
                ("1.1.1  C", Some(0), false),
                ("1.1.2  C", Some(0), true),
                ("1.1.2.1  D", Some(2), false),
                ("2.1  F", None, false)
            ]
        );
        assert_eq!(rows[3].span, entries[4].span);
        assert_eq!(entries[4].title, "D");
        assert_eq!(visible_levels(&entries, (2, 3), false).len(), 3);
        assert!(
            visible_levels(&entries, (4, 4), true)
                .iter()
                .all(|e| e.parent.is_none())
        );
        assert!(visible_levels(&entries, (7, 7), true).is_empty());
    }

    #[test]
    fn markdown_outline_uses_ast_headings_and_source_offsets() {
        let input = "---\ntitle: note\n---\n\n# 同名\n\n### *内层*\n\n```md\n# 不是标题\n```\n\n同名\n====\n\n###### 第六级\n";
        let (entries, truncated) = extract(input).unwrap();
        assert!(!truncated);
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.level, e.title.as_str(), e.parent))
                .collect::<Vec<_>>(),
            [
                (1, "同名", None),
                (3, "内层", Some(0)),
                (1, "同名", None),
                (6, "第六级", Some(2))
            ]
        );
        assert_eq!(&input[entries[1].content..][.."内层".len()], "内层");
        assert_ne!(entries[0].span.start, entries[2].span.start);
    }

    #[test]
    fn collapsed_outline_branch_tracks_real_source_receipts_before_it() {
        use nsh_base::editor::{ExternalEditKind, ExternalSelections};

        let runtime = nsh_core::element::Runtime::default();
        let _enter = runtime.enter();
        let old = "# A\n\n# B\n\n### 子标题\n";
        let (entries, _) = extract(old).unwrap();
        let branch = &entries[1];
        let source = NativeView::fixture(old);
        let mark = ClosedBranch {
            level: branch.level,
            source: source
                .freeze_search_scope(&[(branch.content, branch.span.end)])
                .unwrap(),
        };
        let before = source.snapshot().unwrap();
        assert_eq!(mark.entry(&entries, before.revision), Some(1));
        let insert = branch.span.start;
        let after = source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(insert..insert, "# New\n\n".into())],
                ExternalSelections {
                    ranges: vec![(0, 0)],
                    primary: 0,
                },
                ExternalEditKind::Other,
            )
            .unwrap()
            .snapshot;
        let (entries, _) = extract(&after.rope.to_string()).unwrap();
        let index = mark.entry(&entries, after.revision).unwrap();
        assert_eq!(entries[index].title, "B");
        assert_eq!(index, 2);
        assert_eq!(
            nearest_visible(&entries, 3, &BTreeSet::from([index])),
            index
        );
    }

    #[test]
    fn setext_captions_keep_distinct_suffixes() {
        let markdown = "同名\r\n第一段尾\n====\r\n\r\n同名\n第二段尾\r\n====";
        let (headings, _) = extract(markdown).unwrap();
        assert_eq!(
            headings
                .iter()
                .map(|entry| &entry.title[..])
                .collect::<Vec<_>>(),
            ["同名 第一段尾", "同名 第二段尾"]
        );
        assert_eq!(
            &markdown[headings[1].span.clone()],
            "同名\n第二段尾\r\n===="
        );
    }
}
