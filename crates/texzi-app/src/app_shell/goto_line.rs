use super::{
    CONTROL_STATES, Document, Shell, center_action, color, form_input, frame, line_column,
    shell_glyph,
};
use crate::editor_owner::CursorFeedback;
use nsh_base::editor::EditorApi;
use nsh_core::{LiveRegion, SubmitBehavior, keymap::Keystroke, prelude::*};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;

pub(super) const COMMAND: &str = "texzi.navigation.gotoLine";
pub(super) const PANEL: &str = "line";

const STALE_TARGET: &str = "活动文档已切换，请重新打开转到行/列";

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
            && target.document(&shell).is_none()
        {
            // A form opened for an earlier active view stays invalid even if
            // the user returns to that view before activating an old control.
            form.invalidated.set(true);
        }
    });
}

pub(super) fn status_button(shell: Rc<Shell>, position: CursorFeedback) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .h(px(20.0))
        .px(px(4.0))
        .flex_shrink_0()
        .rounded(px(4.0))
        .app_class(CONTROL_STATES)
        .disabled(shell.settings_active())
        .accessibility_label(position.accessibility_label())
        .child(text(position.caption(shell.compact_menu())).number_of_lines(1))
        .on_press(move |_: &()| shell.run(COMMAND))
}

pub(super) fn open(shell: &Rc<Shell>) {
    let Some(doc) = shell.current().filter(|doc| doc.editable_body_ready()) else {
        return;
    };
    if doc.pending_mode.get().is_some() {
        shell.notice.set("请等待编辑模式切换完成".into());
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
            shell.notice.set("转到行的范围已切换为源码".into());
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
    shell.notice.set("已定位源码行列".into());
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

pub(super) fn panel(shell: Rc<Shell>) -> AnyElement {
    let form = &shell.goto_line;
    let Some(target) = form.target.get() else {
        return view().into_element();
    };
    let value = form.value;
    let error = form.error;
    let composing = form.composing;
    let invalidated = form.invalidated;
    let active = {
        let shell = shell.clone();
        let target = target.clone();
        computed(move || !invalidated.get() && target.document(&shell).is_some())
    };
    let message = computed(move || {
        if active.get() {
            error.get()
        } else {
            Some(STALE_TARGET.into())
        }
    });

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
    let accept_target = target.clone();

    view()
        .p(px(8.0))
        .gap(px(8.0))
        .bg(frame)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(shell_glyph("goto-line", 16.0))
                .child(text("转到行/列")),
        )
        .child(text(
            "按源码行号定位，包含空行。列按字素簇计数，Tab 算 1 列。",
        ))
        .child(
            form_input()
                .element_ref(&form.input)
                .label("目标行号或行:列")
                .placeholder("例如 13 或 13:8")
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
                // Windows reports this only when Escape did not cancel a
                // native IME composition. It owns Escape while composing.
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        close(&input_escape, &input_target);
                    }
                }),
        )
        .child(when(
            move || message.with(Option::is_some),
            move || {
                text(move || message.get().unwrap_or_default())
                    .text_color(|| color("error-fg"))
                    .accessibility_live_region(|| LiveRegion::Polite)
            },
        ))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .capture_keys(KeyCapture::keys([
                    Keystroke::parse_with("escape", false).expect("valid go to line shortcut")
                ]))
                .on_key_down(move |event: &KeyEvent| {
                    if event.default_prevented && !event.repeat && event.key.as_ref() == "Escape" {
                        close(&button_escape, &button_target);
                    }
                })
                .child(
                    center_action(nsh_base::button())
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .app_class(CONTROL_STATES)
                        .accessibility_label("转到指定行列")
                        .disabled(move || !active.get() || composing.get())
                        .child(text("跳转"))
                        .on_press(move |_: &()| confirm(&accept, &accept_target, &value.get())),
                )
                .child(
                    center_action(nsh_base::button())
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .app_class(CONTROL_STATES)
                        .accessibility_label("取消转到行列")
                        .child(text("取消"))
                        .on_press(move |_: &()| close(&shell, &target)),
                ),
        )
        .into_element()
}
