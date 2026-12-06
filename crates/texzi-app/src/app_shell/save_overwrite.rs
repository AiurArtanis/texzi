use super::*;
use tokio::sync::oneshot;

#[derive(Clone, Copy)]
pub(super) struct Confirmation {
    choice: Signal<Option<Rc<Choice>>>,
    cancel: ElementRef,
}

struct Choice {
    path: PathBuf,
    reply: RefCell<Option<oneshot::Sender<bool>>>,
}

impl Confirmation {
    pub(super) fn new() -> Self {
        Self {
            choice: signal_with(None, SignalEquals::Never),
            cancel: element_ref(),
        }
    }

    pub(super) async fn ask(self, path: PathBuf) -> bool {
        let (send, receive) = oneshot::channel();
        self.choice.set(Some(Rc::new(Choice {
            path,
            reply: RefCell::new(Some(send)),
        })));
        let _ = next_frame().await;
        self.cancel.focus();
        receive.await.unwrap_or(false)
    }

    fn answer(self, choice: &Rc<Choice>, overwrite: bool) {
        if self.choice.with(|current| {
            current
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, choice))
        }) {
            self.choice.set(None);
            if let Some(reply) = choice.reply.borrow_mut().take() {
                let _ = reply.send(overwrite);
            }
        }
    }

    pub(super) fn view(self) -> impl IntoElement {
        dynamic(move || {
            let choice = self.choice.get()?;
            let path = choice.path.display().to_string();
            let cancel = {
                let choice = choice.clone();
                move |_: &()| self.answer(&choice, false)
            };
            Some(
                nsh_base::dialog()
                    .label("覆盖已有文件？")
                    .on_cancel(cancel.clone())
                    .child(
                        view()
                            .w(relative(1.0))
                            .max_w(px(420.0))
                            .p(px(16.0))
                            .gap(px(8.0))
                            .bg(|| color("paper"))
                            .text_color(|| color("ink-1"))
                            .child(text("覆盖已有文件？"))
                            .child(text(path))
                            .child(text("保存将替换此文件的内容。"))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        nsh_base::button()
                                            .element_ref(&self.cancel)
                                            .accessibility_label("取消覆盖")
                                            .child(text("取消"))
                                            .on_press(cancel),
                                    )
                                    .child(
                                        nsh_base::button()
                                            .accessibility_label("覆盖文件")
                                            .child(text("覆盖"))
                                            .on_press(move |_: &()| self.answer(&choice, true)),
                                    ),
                            ),
                    )
                    .into_element(),
            )
        })
    }
}
