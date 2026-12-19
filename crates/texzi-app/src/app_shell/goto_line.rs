use super::{
    CONTROL_STATES, Document, Shell, center_action, color, font_size, hints, input_focus,
    local_glass_surface, shell_glyph,
};
use crate::editor_owner::CursorFeedback;
use nsh_base::editor::EditorApi;
use nsh_core::{
    AccessibilityRole, LiveRegion, SubmitBehavior, element::input, keymap::Keystroke, prelude::*,
};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;

pub(super) const COMMAND: &str = "texzi.navigation.gotoLine";
pub(super) const PANEL: &str = "line";

pub(super) const STALE_TARGET: &str = "活动文档已切换，请重新打开转到行/列";
const INVALID_POSITION: &str = "请输入从 1 开始的行或行:列，例如 12 或 12:8";
const CARD_TITLE: &str = "转到行与列";

struct Target {
    document: Weak<Document>,
    second: bool,
    split: bool,
}

impl Target {
    fn document(&self, shell: &Shell) -> Option<Rc<Document>> {
        let document = shell.current()?;
        (self.second == shell.second_active.get()
            && self.split == shell.split.with(Option::is_some)
            && Weak::ptr_eq(&self.document, &Rc::downgrade(&document))
            && !document.displayed_rich()
            && document.pending_mode.get().is_none())
        .then_some(document)
    }
}

pub(super) struct State {
    target: Signal<Option<Rc<Target>>>,
    invalidated: Signal<bool>,
    value: Signal<String>,
    error: Signal<Option<String>>,
    composing: Signal<bool>,
    input: ElementRef,
    focus_epoch: Rc<Cell<u64>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            target: signal_with(None, SignalEquals::Never),
            invalidated: signal(false),
            value: signal(String::new()),
            error: signal(None),
            composing: signal(false),
            input: element_ref(),
            focus_epoch: Rc::new(Cell::new(0)),
        }
    }

    pub(super) fn composing(&self) -> bool {
        self.composing.get()
    }

    pub(super) fn focus_epoch(&self) -> u64 {
        self.focus_epoch.get()
    }

    pub(super) fn advance_focus(&self) {
        self.focus_epoch.set(self.focus_epoch.get().wrapping_add(1));
    }

    pub(super) fn chrome_focus(&self) -> ElementRef {
        let scope = element_ref();
        let epoch = self.focus_epoch.clone();
        scope.on_focus_in(move || epoch.set(epoch.get().wrapping_add(1)));
        scope
    }

    fn is_latest(&self, target: &Rc<Target>) -> bool {
        self.target
            .with_untracked(|open| open.as_ref().is_some_and(|open| Rc::ptr_eq(open, target)))
    }
}

pub(super) fn install(shell: &Rc<Shell>) {
    let shell = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = shell.upgrade() else {
            return;
        };
        let form = &shell.goto_line;
        if shell.panel.get() != PANEL {
            form.composing.set(false);
        } else if let Some(target) = form.target.get()
            && !form.invalidated.get_untracked()
            && target.document(&shell).is_none()
        {
            // A form opened for an earlier active view stays invalid even if
            // the user returns to that view before activating an old control.
            form.invalidated.set(true);
            shell.notice.set(STALE_TARGET.into());
        }
    });
}

pub(super) fn status_button(shell: Rc<Shell>, position: CursorFeedback) -> nsh_base::ButtonElement {
    let preferences = shell.settings.clone();
    let label = position.accessibility_label();
    center_action(nsh_base::button())
        .h(px(20.0))
        .px(px(4.0))
        .flex_shrink_0()
        .rounded(px(4.0))
        .app_class(CONTROL_STATES)
        .disabled(shell.settings_active())
        .accessibility_label(move || {
            Some(SharedString::from(
                preferences.shortcut_hint(COMMAND).map_or_else(
                    || label.clone(),
                    |key| {
                        crate::i18n::format("goto.shortcut", &[("position", &label), ("key", &key)])
                    },
                ),
            ))
        })
        .child(text(position.caption(shell.compact_menu())).number_of_lines(1))
        .on_press(move |_: &()| shell.run(COMMAND))
}

pub(super) fn open(shell: &Rc<Shell>) {
    let Some(doc) = shell.current().filter(|doc| doc.editable_body_ready()) else {
        return;
    };
    if doc.pending_mode.get().is_some() {
        shell
            .notice
            .set(crate::i18n::text("goto.waitForTheModeSwitchToComplete").into());
        return;
    }
    let was_rich = doc.displayed_rich();
    let replacing = shell.panel.get() == PANEL;
    let form = &shell.goto_line;
    batch(|| {
        // Keep the existing behavior for the command in a Markdown view.
        // Capture the target only after its deliberate switch to source.
        doc.gate.to_source();
        if doc.displayed_rich() {
            shell.notice.set(doc.gate.status.get());
            return;
        }
        let target = Rc::new(Target {
            document: Rc::downgrade(&doc),
            second: shell.second_active.get(),
            split: shell.split.with(Option::is_some),
        });
        form.value.set(String::new());
        form.error.set(None);
        form.composing.set(false);
        form.invalidated.set(false);
        form.target.set(Some(target));
        shell.panel.set(PANEL.into());
        if was_rich {
            shell
                .notice
                .set(crate::i18n::text("goto.goToNowUsesSourceLines").into());
        } else if shell.notice.with(|message| message == STALE_TARGET) {
            shell.notice.set(String::new());
        }
        if replacing {
            form.input.focus();
        }
    });
}

fn latest_visible(shell: &Shell, target: &Rc<Target>) -> bool {
    shell.panel.get_untracked() == PANEL && shell.goto_line.is_latest(target)
}

fn can_close(shell: &Shell, target: &Rc<Target>) -> bool {
    latest_visible(shell, target) && !shell.modal.get() && !shell.goto_line.composing()
}

fn close(shell: &Rc<Shell>, target: &Rc<Target>) {
    if !can_close(shell, target) {
        return;
    }
    if shell.goto_line.invalidated.get() || target.document(shell).is_none() {
        // A newer editor or control owns focus after the target has changed.
        shell.panel.set(String::new());
    } else {
        shell.close_panel();
    }
}

pub(super) fn escape(shell: &Rc<Shell>) {
    if let Some(target) = shell.goto_line.target.get_untracked() {
        close(shell, &target);
    }
}

fn confirm(shell: &Rc<Shell>, target: &Rc<Target>, value: &str) {
    if !can_close(shell, target) {
        return;
    }
    let form = &shell.goto_line;
    let Some(doc) = target.document(shell).filter(|_| !form.invalidated.get()) else {
        shell.panel.set(String::new());
        return;
    };
    if doc.gate.busy() {
        return;
    }
    form.value.set(value.into());
    let result =
        line_column(value).and_then(|(line, column)| doc.source.go_to_line_column(line, column));
    if let Err(error) = result {
        form.error.set(Some(error));
        form.input.focus();
        return;
    }

    shell.close_panel();
    shell
        .notice
        .set(crate::i18n::text("goto.sourcePositionLocated").into());
    let target = target.clone();
    let window = Rc::downgrade(shell);
    shell.owner.run(|| {
        spawn(async move {
            // The native editor consumes the external selection at commit.
            let _ = next_frame().await;
            if let Some(window) = window.upgrade()
                && window.panel.get_untracked().is_empty()
                && !window.modal.get()
                && window.goto_line.is_latest(&target)
                && let Some(doc) = target.document(&window)
                && let Some(api) = doc.reference.api::<EditorApi>()
            {
                api.reveal_primary_caret(None);
            }
        })
    });
}

fn line_column(value: &str) -> Result<(usize, usize), String> {
    let value = value.trim();
    let (line, column) = value.split_once([':', '：', ',']).unwrap_or((value, "1"));
    let parse = |value: &str| value.trim().parse::<usize>().ok().filter(|n| *n > 0);
    match (parse(line), parse(column)) {
        (Some(line), Some(column)) => Ok((line, column)),
        _ => Err(crate::i18n::registry_text("goto.invalid", INVALID_POSITION).into()),
    }
}

pub(super) fn overlay(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        if shell.panel.get() != PANEL {
            return None;
        }
        let target = shell.goto_line.target.get()?;
        let layout = shell.clone();
        let position = computed(move || {
            let available = layout.content_width();
            let width = (available - 24.0).clamp(0.0, 368.0);
            (px((available - width) / 2.0), px(width))
        });
        Some(
            nsh_core::element::overlay()
                .absolute()
                .top(px(44.0))
                .left(move || position.get().0)
                .w(move || position.get().1)
                .z_index(3)
                .window_drag(false)
                .child(card(shell.clone(), target)),
        )
    })
}

fn card(shell: Rc<Shell>, target: Rc<Target>) -> impl IntoElement {
    let form = &shell.goto_line;
    let value = form.value;
    let error = form.error;
    let composing = form.composing;
    let invalidated = form.invalidated;
    let active = {
        let shell = shell.clone();
        let target = target.clone();
        computed(move || !invalidated.get() && target.document(&shell).is_some())
    };
    let message = computed(move || if active.get() { error.get() } else { None });

    let change = shell.clone();
    let change_target = target.clone();
    let composition = shell.clone();
    let composition_target = target.clone();
    let submit = shell.clone();
    let submit_target = target.clone();
    let input_escape = shell.clone();
    let input_target = target.clone();
    let button_escape = shell.clone();
    let button_target = target.clone();
    let accept = shell.clone();
    let accept_target = target;

    // NSH intentionally gives editable inputs :focus-visible even on a click.
    // The hint anchor exposes the keyboard-only focus transition. Keep the
    // observer closed: the field gets a ring, never a second popup.
    let keyboard = signal(false);
    let input = input()
        .element_ref(&form.input)
        .label(crate::i18n::text("goto.targetLineOrLineColumn"))
        .placeholder(crate::i18n::text("goto.example13Or138"))
        .h(px(28.0))
        .px(px(4.0))
        .min_w(px(0.0))
        .flex_1()
        .rounded(px(5.0))
        .bg(|| color("surface-recessed"))
        .style_when(move || keyboard.get(), input_focus)
        .auto_focus(true)
        .submit_behavior(SubmitBehavior::Submit)
        .value(move || value.get())
        .on_change(move |text: &str| {
            if latest_visible(&change, &change_target) {
                value.set(text.into());
                error.set(None);
            }
        })
        .on_composition_change(move |event: &Composition| {
            if latest_visible(&composition, &composition_target) {
                composing.set(event.composing);
            }
        })
        .on_submit(move |value: &str| confirm(&submit, &submit_target, value))
        // The native input owns Escape while cancelling an IME composition.
        .on_key_press(move |key: &str| {
            if key == "Escape" {
                close(&input_escape, &input_target);
            }
        });
    let modality = nsh_core::element::overlay()
        .anchor(&form.input)
        .hint(std::time::Duration::ZERO)
        .hint_open(Some(false))
        .pointer_events(PointerEvents::None)
        .on_hint_show(move |reason: &HintReason| keyboard.set(*reason == HintReason::Focus))
        .on_hint_hide(move |_: &HintReason| keyboard.set(false));

    view()
        .relative()
        .w_full()
        // A dialog already exposes its role. Explicit grouping folds away the live error text.
        .role(AccessibilityRole::Dialog)
        .label(crate::i18n::registry_text("goto.title", CARD_TITLE))
        .child(local_glass_surface(px(11.0)))
        .child(
            view()
                .rounded(px(11.0))
                .overflow_hidden()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .child(shell_glyph("chevron-right", 16.0))
                        .child(input)
                        .child(modality)
                        .child(
                            view()
                                .flex_shrink_0()
                                .capture_keys(KeyCapture::keys([Keystroke::parse_with(
                                    "escape", false,
                                )
                                .expect("valid go to line shortcut")]))
                                .on_key_down(move |event: &KeyEvent| {
                                    if event.default_prevented
                                        && !event.repeat
                                        && event.key.as_ref() == "Escape"
                                    {
                                        close(&button_escape, &button_target);
                                    }
                                })
                                .child(
                                    center_action(nsh_base::button())
                                        .h(px(28.0))
                                        .w(px(28.0))
                                        .rounded(px(5.0))
                                        .bg(|| color("iris"))
                                        .text_color(|| color("on-primary"))
                                        .app_class(CONTROL_STATES)
                                        .accessibility_label(crate::i18n::text(
                                            "goto.goToLineAndColumn",
                                        ))
                                        .disabled(move || !active.get() || composing.get())
                                        .child(hints::content(
                                            hints::Group::Controls,
                                            "goto-line",
                                            || true,
                                            || {
                                                SharedString::from(crate::i18n::text(
                                                    "goto.jumpToLine",
                                                ))
                                            },
                                            || Some(SharedString::from("Enter")),
                                            || None,
                                        ))
                                        .child(shell_glyph("goto-line", 16.0))
                                        .on_press(move |_: &()| {
                                            confirm(&accept, &accept_target, &value.get())
                                        }),
                                ),
                        ),
                )
                .child(when(
                    move || message.with(Option::is_some),
                    move || {
                        view()
                            .border_t(px(1.0))
                            .border_t_color(|| color("seam"))
                            .px(px(12.0))
                            .pt(px(6.0))
                            .pb(px(8.0))
                            .child(
                                text(move || message.get().unwrap_or_default())
                                    .text_color(|| color("error-fg"))
                                    .text_size(px(font_size("meta")))
                                    .accessibility_live_region(|| LiveRegion::Polite),
                            )
                    },
                )),
        )
}
