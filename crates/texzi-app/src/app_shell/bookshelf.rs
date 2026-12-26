use super::{divider as divider_color, *};
use nsh_core::{AccessibilityActionDef, AccessibilityValue, Cursor, keymap::When};

#[cfg(test)]
mod tests;

const HANDLE: f32 = 14.0;
const DESK_MIN: f32 = 116.0;
const LIBRARY_MIN: f32 = 56.0;
const KEY_STEP: f32 = 16.0;
const DIVIDER_LABEL: &str = "调整案头在读与书库目录高度";

#[derive(Clone, Copy, PartialEq)]
struct Height {
    total: f32,
    upper: f32,
    min: f32,
    max: f32,
}

impl Height {
    fn new(height: f32, share: f32) -> Self {
        let total = (height - HANDLE).max(0.0);
        let fit = (total / (DESK_MIN + LIBRARY_MIN)).min(1.0);
        let min = DESK_MIN * fit;
        let max = (total - LIBRARY_MIN * fit).max(min);
        Self {
            total,
            upper: (share * total).clamp(min, max),
            min,
            max,
        }
    }

    fn proportion(self, height: f32) -> f32 {
        height / self.total.max(1.0)
    }
}

#[derive(Clone, Copy)]
struct Drag {
    start: f32,
    layout: Height,
}

struct Divider {
    shell: Rc<Shell>,
    height: Signal<f32>,
    share: Memo<f32>,
    preview: Signal<Option<f32>>,
    drag: Cell<Option<Drag>>,
}

impl Divider {
    fn layout(&self) -> Height {
        Height::new(self.height.get(), self.share.get())
    }

    fn can_adjust(&self) -> bool {
        let layout = self.layout();
        !self.shell.modal.get() && layout.max > layout.min + 1.0
    }

    fn cancel(&self) {
        self.drag.set(None);
        self.preview.set(None);
    }

    fn position(&self, event: &ResponderEvent) -> Option<f32> {
        let drag = self.drag.get()?;
        let layout = self.layout();
        if !self.can_adjust() || drag.layout != layout {
            return None;
        }
        let upper = (layout.upper + event.page.y.0 - drag.start).clamp(layout.min, layout.max);
        Some(layout.proportion(upper))
    }

    fn save(&self, share: f32) {
        let layout = self.layout();
        if (share - layout.proportion(layout.upper)).abs() < 0.0005 {
            return;
        }
        self.shell.settings.apply(
            settings::BOOKSHELF_DESK_SHARE,
            None,
            Some(((share * 1000.0).round() as i64).into()),
        );
    }

    fn step(&self, by: f32) {
        if self.can_adjust() && self.drag.get().is_none() {
            let layout = self.layout();
            self.save(layout.proportion((layout.upper + by).clamp(layout.min, layout.max)));
        }
    }
}

fn divider(state: Rc<Divider>) -> View {
    let focus = signal(false);
    let keys = state.clone();
    effect(move || {
        if !focus.get() {
            return;
        }
        let options = KeyOptions {
            when: When::NotEditing,
            for_focus: true,
            repeat: true,
            ..Default::default()
        };
        for (key, by) in [("up", -KEY_STEP), ("down", KEY_STEP)] {
            let target = keys.clone();
            on_key_with(key, options, move |_| target.step(by));
        }
        let cancel = keys.clone();
        on_key_with("escape", options, move |_| cancel.cancel());
    });
    let grip = state.preview;
    let claim = state.clone();
    let begin = state.clone();
    let moved = state.clone();
    let release = state.clone();
    let terminate = state.clone();
    let blur = state.clone();
    let action = state.clone();
    view()
        .test_id("texzi.bookshelf.divider")
        .group_named("bookshelf-divider")
        .h(px(HANDLE))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor(Cursor::RowResize)
        .app_class("focus-visible:outline-2 focus-visible:outline-ring")
        .accessible(true)
        .role(AccessibilityRole::Adjustable)
        .label(crate::i18n::registry_text(
            "shelf.adjustHeight",
            DIVIDER_LABEL,
        ))
        .focusable(true)
        .accessibility_value(move || {
            let layout = state.layout();
            Some(AccessibilityValue {
                min: Some(layout.proportion(layout.min) * 100.0),
                max: Some(layout.proportion(layout.max) * 100.0),
                now: Some(grip.get().unwrap_or(layout.proportion(layout.upper)) * 100.0),
                ..Default::default()
            })
        })
        .accessibility_actions(
            ["increment", "decrement"]
                .map(|name| AccessibilityActionDef {
                    name: name.into(),
                    label: None,
                })
                .to_vec(),
        )
        .on_accessibility_action(move |name: &str| match name {
            "increment" => action.step(KEY_STEP),
            "decrement" => action.step(-KEY_STEP),
            _ => {}
        })
        .on_focus(move || focus.set(true))
        .on_blur(move || {
            focus.set(false);
            blur.cancel();
        })
        .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
            if claim.can_adjust() {
                request.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |event: &ResponderEvent| {
            begin.drag.set(Some(Drag {
                start: event.page.y.0,
                layout: begin.layout(),
            }));
        })
        .on_responder_move(move |event: &ResponderEvent| {
            if let Some(next) = moved.position(event) {
                moved.preview.set(Some(next));
            }
        })
        .on_responder_release(move |event: &ResponderEvent| {
            if let Some(next) = release.position(event) {
                release.save(next);
            }
            release.cancel();
        })
        .on_responder_terminate(move |_: &ResponderEvent| terminate.cancel())
        .child(
            view()
                .pointer_events(PointerEvents::None)
                .w(px(30.0))
                .h(px(3.0))
                .rounded_full()
                .bg(|| color("seam-strong"))
                .group_hover_named("bookshelf-divider", |v| v.w(px(46.0)).bg(|| color("iris")))
                .style_when(
                    move || grip.get().is_some(),
                    |v| v.w(px(46.0)).bg(|| color("iris")),
                ),
        )
}

pub(super) fn sidebar(shell: Rc<Shell>, compact: bool) -> impl IntoElement {
    let state = Rc::new(Divider {
        shell: shell.clone(),
        height: signal(0.0),
        share: computed({
            let settings = shell.settings.clone();
            move || {
                settings
                    .effective(settings::BOOKSHELF_DESK_SHARE, None)
                    .0
                    .as_i64()
                    .expect("registered bookshelf share is an integer") as f32
                    / 1000.0
            }
        }),
        preview: signal(None),
        drag: Cell::new(None),
    });
    let measure = state.clone();
    let share = computed({
        let state = state.clone();
        move || {
            let layout = state.layout();
            state.preview.get().unwrap_or_else(|| {
                if layout.total > 0.0 {
                    layout.proportion(layout.upper)
                } else {
                    state.share.get()
                }
            })
        }
    });
    view().flex_1().min_h(px(0.0)).p(px(8.0)).child(
        view()
            .flex_1()
            .min_h(px(0.0))
            .on_layout(move |bounds: &Bounds<Points>| {
                let height = bounds.size.height.0;
                if measure.height.get_untracked() != height {
                    measure.height.set(height);
                    measure.cancel();
                }
            })
            .child(
                view()
                    .min_h(px(0.0))
                    .basis(px(0.0))
                    .flex_grow(move || share.get())
                    .child(desk(shell.clone(), compact).flex_1()),
            )
            .child(divider(state))
            .child(
                view()
                    .min_h(px(0.0))
                    .basis(px(0.0))
                    .flex_grow(move || 1.0 - share.get())
                    .child(library(shell).flex_1()),
            ),
    )
}

// The native overlay scroll track occupies the last 8 DIP. Only rows
// crossing a floating button need additional clearance.
#[derive(Clone, Copy)]
struct Corners {
    offset: Signal<f32>,
    height: Signal<f32>,
    compact: bool,
}

fn trailing_space(top: f32, bottom: f32, height: f32, compact: bool) -> f32 {
    if height <= 0.
        || bottom <= top
        || (compact && top < 28. && bottom > -4.)
        || (bottom > height - 34. && top < height + 4.)
    {
        47.
    } else {
        8.
    }
}

const BOTTOM_ROOM: f32 = 44.;

#[derive(Clone, Copy)]
struct RowFrame(Signal<(f32, f32)>);

// ContextMenu inserts a view around its trigger. Its trigger's local y
// is always zero, so measure the direct child of the scrolling stack.
pub(super) fn row_slot(shell: Rc<Shell>, key: tab_actions::Row) -> Option<View> {
    use tab_actions::Row;
    let corners = use_context::<Corners>()?;
    let frame = signal((0., 0.));
    provide_context(RowFrame(frame));
    let strip = shell.tab_drag.strip;
    let active = computed(move || {
        if shell.settings_active() {
            key == Row::Settings
        } else if let Some(id) = shell.results.active.get() {
            key == Row::Results(id)
        } else {
            key == Row::Document(shell.active.get())
        }
    });
    effect(move || {
        if !active.get() {
            return;
        }
        let (y, h) = frame.get();
        let viewport = corners.height.get();
        if h <= 0. || viewport <= 0. {
            return;
        }
        // Follow activation and layout, never a manual scroll. Leave the
        // same room for the floating button as the real trailing padding.
        let offset = corners.offset.get_untracked();
        let top = (y - 1.0_f32).max(0.);
        let end = (y + h + BOTTOM_ROOM - viewport).min(top);
        let target = offset.clamp(end.max(0.), top);
        if (target - offset).abs() > 0.5 {
            strip.scroll_to(point(px(0.), px(target)), false);
        }
    });
    Some(
        view()
            .w_full()
            .min_w(px(0.))
            .flex_shrink_0()
            .on_layout(move |b: &Bounds<Points>| {
                let next = (b.origin.y.0, b.size.height.0);
                if frame.get_untracked() != next {
                    frame.set(next);
                }
            }),
    )
}

pub(super) fn clear_corners(row: View) -> View {
    let Some(corners) = use_context::<Corners>() else {
        return row;
    };
    let Some(RowFrame(frame)) = use_context::<RowFrame>() else {
        return row;
    };
    row.pr(move || {
        let (y, h) = frame.get();
        let top = y - corners.offset.get();
        px(trailing_space(
            top,
            top + h,
            corners.height.get(),
            corners.compact,
        ))
    })
}

fn desk(shell: Rc<Shell>, compact: bool) -> View {
    let corners = Corners {
        offset: signal(0.),
        height: signal(0.),
        compact,
    };
    provide_context(corners);
    let docs = shell.docs;
    let create = shell.clone();
    let close = shell.clone();
    view()
        .test_id("texzi.bookshelf.desk")
        .role(AccessibilityRole::Group)
        .label(move || {
            SharedString::from(crate::i18n::format(
                "shelf.open",
                &[("count", &docs.with(Vec::len))],
            ))
        })
        .relative()
        .min_h(px(0.0))
        .overflow_hidden()
        .rounded(px(9.0))
        .p(px(6.0))
        // Align the scrollbar to the desk edge. The two independent corner
        // controls occupy only their own bounds, even at a partial row.
        .pr(px(0.0))
        .gap(px(4.0))
        .bg(|| color("paper-subtle"))
        .border(border_width)
        .border_color(divider_color)
        .child(crate::origami::ribbon(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(2.0))
                .pointer_events(PointerEvents::None),
        ))
        .child(
            scroll()
                .test_id("texzi.bookshelf.tabs")
                .on_layout(move |b: &Bounds<Points>| corners.height.set(b.size.height.0))
                .on_scroll(move |e: &nsh_core::element::ScrollEvent| {
                    corners.offset.set(e.offset.y.0)
                })
                .element_ref(&shell.tab_drag.strip)
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .p(px(1.0))
                        .pb(px(BOTTOM_ROOM))
                        .gap(px(4.0))
                        .accessibility_elements_hidden(spotlight_covers_controls(shell.panel))
                        .child(workbench_tabs(shell.clone(), true))
                        .child(viewer::tab(shell, true)),
                ),
        )
        .child(
            view()
                .absolute()
                .right(px(16.0))
                .bottom(px(8.0))
                .flex_row()
                .gap(px(4.0))
                .items_center()
                .pointer_events(PointerEvents::BoxNone)
                .child(when(
                    move || docs.with(Vec::is_empty),
                    || {
                        text(crate::i18n::text("shelf.empty"))
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .text_size(px(font_size("meta")))
                            .text_color(secondary_foreground)
                    },
                ))
                .child(
                    view()
                        .test_id("texzi.bookshelf.add")
                        .size(px(28.))
                        .items_center()
                        .justify_center()
                        .shadow([
                            nsh_core::BoxShadow {
                                offset_y: px(4.),
                                blur: px(12.),
                                color: nsh_core::Color(0x14182a2e),
                                ..Default::default()
                            },
                            nsh_core::BoxShadow {
                                offset_y: px(1.),
                                blur: px(3.),
                                color: nsh_core::Color(0x14182a1a),
                                ..Default::default()
                            },
                        ])
                        .rounded(px(8.0))
                        .bg(spotlight::card_paper)
                        .style_when(spotlight::frosted_backdrop, |style| {
                            style.backdrop_blur(px(14.0))
                        })
                        .child(
                            icon_button(ADD_ICON, crate::i18n::text("shell.newTab"), 28.0, 16.0)
                                .border(px(1.5))
                                .border_color(|| color("iris-border"))
                                .rounded(px(8.))
                                .text_color(|| color("iris"))
                                .on_press(move |_: &()| create.run("texzi.file.new")),
                        ),
                ),
        )
        .child(compact.then(|| {
            view().absolute().right(px(18.0)).top(px(8.0)).child(
                icon_button(
                    CLOSE_ICON,
                    crate::i18n::text("shell.closeExplorer"),
                    24.0,
                    12.0,
                )
                .on_press(move |_: &()| {
                    close.close_navigation_drawer();
                    close.restore_editor_focus();
                }),
            )
        }))
}

fn library(shell: Rc<Shell>) -> View {
    let root = shell.root;
    view()
        .test_id("texzi.bookshelf.library")
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(4.0))
        .rounded(px(9.0))
        .bg(|| color("mica-sidebar"))
        .border(border_width)
        .border_color(divider_color)
        .role(AccessibilityRole::Group)
        .label(move || {
            SharedString::from(root.with(|p| {
                p.as_ref().and_then(|path| path.file_name()).map_or_else(
                    || crate::i18n::text("shelf.library").to_owned(),
                    |name| {
                        crate::i18n::format(
                            "shelf.libraryTitle",
                            &[("name", &name.to_string_lossy())],
                        )
                    },
                )
            }))
        })
        .child(dynamic(move || folder(shell.clone(), true)))
}

pub(super) fn selection_accent(selected: impl Fn() -> bool + Clone + 'static) -> View {
    workbench_switch_motion::tab_accent(
        view()
            .absolute()
            .left(px(0.0))
            .top(px(5.0))
            .bottom(px(5.0))
            .w(px(3.0))
            .rounded_full()
            .pointer_events(PointerEvents::None),
        selected,
        true,
    )
}

pub(super) fn card(shell: Rc<Shell>, doc: Rc<Document>) -> View {
    let selected = computed({
        let shell = shell.clone();
        let id = doc.id;
        move || {
            shell.active.get() == id
                && !shell.settings_active()
                && shell.results.active.get().is_none()
        }
    });
    let target = tab_actions::Target::Document(doc.id);
    let locked = computed({
        let shell = shell.clone();
        move || shell.tab_actions.locked(target)
    });
    let selected_doc = doc.clone();
    let naming_doc = doc.clone();
    let naming_shell = shell.clone();
    let metadata = doc.clone();
    let metadata_root = shell.root;
    let close = shell.clone();
    let open = shell.clone();
    let file_icon_doc = doc.clone();
    clear_corners(view())
        .relative()
        .group_named(TAB_CLOSE_GROUP)
        .w_full()
        .min_w(px(0.0))
        .h(px(32.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .rounded(px(7.0))
        .border(border_width)
        .border_color(move || {
            if selected.get() {
                divider_color()
            } else {
                rgba(0).into()
            }
        })
        .bg(move || {
            if selected.get() {
                current_color("tab-active-bg")
            } else {
                rgba(0).into()
            }
        })
        .transition_colors()
        .duration(workbench_switch_motion::tab_duration)
        .style_when(
            move || selected.get() && border_width().0 <= 1.0,
            |v| {
                v.shadow([nsh_core::BoxShadow {
                    offset_y: px(1.0),
                    blur: px(4.0),
                    color: nsh_core::Color(0x00000018),
                    ..Default::default()
                }])
            },
        )
        .child(selection_accent(move || selected.get()))
        .child(
            nsh_base::button()
                .h_full()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .items_start()
                .justify_center()
                .pl(px(10.0))
                .pr(px(3.0))
                .gap(px(2.0))
                .rounded(px(7.0))
                .app_class(CONTROL_STATES)
                .accessibility_label(move || {
                    Some(SharedString::from(save_status::tab_accessibility_label(
                        &naming_shell,
                        &naming_doc,
                    )))
                })
                .selected(selected)
                .on_press(move |_: &()| open.press_primary_tab(doc.id))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .w_full()
                        .min_w(px(0.0))
                        .child(dynamic(move || {
                            crate::origami_icons::glyph(
                                if file_icon_doc.is_markdown() {
                                    "markdown-doc"
                                } else {
                                    "file-code"
                                },
                                15.0,
                            )
                            .flex_shrink_0()
                        }))
                        .child(tab_actions::document_tab_title(
                            shell.clone(),
                            selected_doc.clone(),
                        ))
                        .child(when(
                            move || save_status::is_dirty(&selected_doc),
                            || {
                                view()
                                    .size(px(6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(|| color("warning-fg"))
                            },
                        )),
                ),
        )
        .tooltip(
            nsh_base::tooltip().child(
                text(move || {
                    let mode = if metadata.displayed_rich() {
                        crate::i18n::text("shell.richText").into()
                    } else {
                        metadata.source_language().map_or_else(
                            || crate::i18n::text("shell.plainText").into(),
                            |kind| crate::i18n::format("shelf.plain", &[("kind", &kind.label)]),
                        )
                    };
                    metadata.path.with(|path| {
                        let Some(parent) = path.as_deref().and_then(Path::parent) else {
                            return mode.clone();
                        };
                        let root = metadata_root.get();
                        let relative = root
                            .as_deref()
                            .and_then(|base| parent.strip_prefix(base).ok());
                        let directory = relative
                            .filter(|path| !path.as_os_str().is_empty())
                            .map(|path| path.to_string_lossy().into_owned())
                            .or_else(|| {
                                parent
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                            });
                        directory.map_or_else(|| mode.clone(), |dir| format!("{dir} · {mode}"))
                    })
                })
                .max_w(px(340.))
                .text_size(px(font_size("meta"))),
            ),
        )
        .child(when(locked, tab_actions::lock_badge))
        .child(when(
            move || !locked.get(),
            move || {
                let close = close.clone();
                tab_close_button(
                    close.clone(),
                    crate::i18n::text("shelf.closeTab"),
                    move || selected.get(),
                    move || tab_actions::request_close(&close, target),
                )
            },
        ))
}
