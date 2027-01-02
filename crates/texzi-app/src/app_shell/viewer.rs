//! Transient read-only surfaces. No viewer object is a document, a tab
//! handoff destination, or a recovery/undo entry.
use super::*;
use crate::i18n::text as tr;
use decode::Picture;
use nsh_core::element::timer;
use std::time::Duration;
use surface::{button, canvas};

mod camera;
mod decode;
mod diagram;
mod link;
mod surface;
#[cfg(test)]
mod tests;
pub(crate) use diagram::inline;
pub(super) use diagram::provide;

struct Full {
    picture: Picture,
    restore: Option<WindowMode>,
    id: u64,
}
pub(super) struct State {
    path: Signal<Option<PathBuf>>,
    pub(super) active: Signal<bool>,
    target: RefCell<Option<link::Target>>,
    generation: Signal<u64>,
    full: Signal<Option<Rc<Full>>>,
    serial: Cell<u64>,
    pub(super) focus: ElementRef,
    full_focus: ElementRef,
}
impl State {
    pub(super) fn new() -> Self {
        Self {
            path: signal(None),
            active: signal(false),
            target: Default::default(),
            generation: signal(0),
            full: signal_with(None, SignalEquals::Never),
            serial: Cell::new(0),
            focus: element_ref(),
            full_focus: element_ref(),
        }
    }
    pub(super) fn expanded(&self) -> bool {
        self.full.with(Option::is_some)
    }
    pub(super) fn leave(&self, s: &Shell) {
        if let Some(old) = self.full.get_untracked() {
            self.full.set(None);
            if let Some(prior) = old.restore {
                s.window.set_mode(prior);
            }
        }
    }
    pub(super) fn deactivate(&self, s: &Shell) {
        self.leave(s);
        self.active.set(false);
        self.target.replace(None);
    }
}

fn extension(p: &Path) -> String {
    p.extension()
        .and_then(|x| x.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}
pub(super) fn supports(path: &Path) -> bool {
    matches!(extension(path).as_str(), "svg" | "jpg" | "jpeg" | "png")
}
fn expand(s: &Shell, picture: Picture) -> u64 {
    let v = &s.viewer;
    let id = v.serial.get().wrapping_add(1);
    v.serial.set(id);
    let prior = s
        .window
        .state()
        .map(|state| state.mode)
        .unwrap_or(WindowMode::Normal);
    let restore = (!s.zen.get_untracked() && prior != WindowMode::FullScreen).then_some(prior);
    v.full.set(Some(Rc::new(Full {
        picture,
        restore,
        id,
    })));
    if restore.is_some() {
        s.window.set_mode(WindowMode::FullScreen);
    }
    let focus = v.full_focus;
    let full = v.full;
    s.owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if full.get_untracked().is_some_and(|f| f.id == id) {
                focus.focus();
            }
        })
    });
    id
}

pub(super) fn exit_full(s: &Rc<Shell>) {
    s.viewer.leave(s);
    s.restore_editor_focus();
}

pub(super) fn overlay(s: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        let f = s.viewer.full.get()?;
        let close = s.clone();
        Some(
            view()
                .test_id("texzi.viewer.full")
                .absolute()
                .inset(px(0.))
                .element_ref(&s.viewer.full_focus)
                .focusable(true)
                .bg(|| color("paper"))
                .child(canvas(
                    f.picture.clone(),
                    move || exit_full(&close),
                    surface::Canvas::Fullscreen,
                )),
        )
    })
}

pub(super) fn open(s: &Rc<Shell>, path: PathBuf) {
    if s.handoff_pending.get()
        || s.modal.get()
        || s.current()
            .is_some_and(|d| d.gate.busy() || d.controls.open())
    {
        return;
    }
    let target = if s.viewer.active.get_untracked() {
        s.viewer.target.take()
    } else {
        link::Target::capture(s)
    };
    s.show_documents();
    s.leave_editor_document(None);
    s.viewer.target.replace(target);
    s.viewer.path.set(Some(path));
    s.viewer.active.set(true);
    s.viewer.generation.update(|v| *v = v.wrapping_add(1));
    s.restore_editor_focus();
}
pub(super) fn close(s: &Rc<Shell>) {
    let was_active = s.viewer.active.get_untracked();
    s.viewer.path.set(None);
    if was_active {
        s.viewer.deactivate(s);
        s.restore_editor_focus();
    }
}
pub(super) fn tab(s: Rc<Shell>, shelf: bool) -> impl IntoElement {
    dynamic(move || {
        let p = s.viewer.path.get()?;
        let here = element_ref();
        let active = s.viewer.active;
        let label_ink = move || {
            color(if active.get() {
                "selected-text"
            } else {
                "ink-1"
            })
        };
        if !shelf {
            tab_drag::reveal_when_active(&s, here, move || active.get());
        }
        let title = p.file_name()?.to_string_lossy().into_owned();
        let tabs = use_context::<selection_motion::Tabs>();
        cleanup(move || {
            if let Some(tabs) = tabs {
                tabs.forget(selection_motion::Tab::Viewer);
            }
        });
        let (select, exit) = (s.clone(), s.clone());
        Some(
            view()
                .element_ref(&here)
                .on_layout(move |b: &Bounds<Points>| {
                    let (at, size) = if shelf {
                        (b.origin.y.0, b.size.height.0)
                    } else {
                        (b.origin.x.0, b.size.width.0)
                    };
                    if let Some(tabs) = tabs {
                        tabs.report(selection_motion::Tab::Viewer, at, size);
                    }
                })
                .h(px(if shelf { bookshelf::ROW_HEIGHT } else { 32. }))
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .when(shelf, |v| v.w_full())
                .when(!shelf, |v| v.w(px(168.)))
                .bg(move || {
                    color(if active.get() {
                        "selected-bg"
                    } else {
                        "paper-subtle"
                    })
                })
                .child(
                    nsh_base::button()
                        .selected(move || active.get())
                        .accessibility_label(title.clone())
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .pl(px(8.))
                        .child(if shelf {
                            let hint = title.clone();
                            tab_actions::measured_title(
                                move || title.clone(),
                                || false,
                                move || hint.clone(),
                            )
                            .flex_1()
                            .text_color(label_ink)
                            .into_element()
                        } else {
                            text(title).truncate().text_color(label_ink).into_element()
                        })
                        .on_press(move |_: &()| {
                            if !active.get_untracked() {
                                open(&select, p.clone())
                            }
                        }),
                )
                .child(
                    icon_button(
                        "close",
                        tr("viewer.close"),
                        if shelf { 22. } else { 26. },
                        if shelf { 14. } else { 13. },
                    )
                    .text_color(label_ink)
                    .on_press(move |_: &()| close(&exit)),
                ),
        )
    })
}

pub(super) fn body(s: Rc<Shell>) -> View {
    let v = &s.viewer;
    let generation = v.generation.get();
    let path = v.path.get().unwrap_or_default();
    let label = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let state = signal_with(None, SignalEquals::Never);
    let notice = signal("");
    let owner = Rc::downgrade(&s);
    let file = path.clone();
    spawn(async move {
        let current = || {
            owner.upgrade().filter(|s| {
                s.viewer.active.get_untracked() && s.viewer.generation.get_untracked() == generation
            })
        };
        let result = decode::serial(move || decode::load(&file)).await;
        if current().is_none() {
            return;
        }
        let stamp = result.as_ref().ok().map(|(_, st)| *st);
        state.set(Some(result));
        if let Some(stamp) = stamp {
            loop {
                timer(Duration::from_secs(1)).await;
                if current().is_none() {
                    return;
                }
                let entry = path.clone();
                let ok = decode::serial(move || Ok(stamp.current(&entry))).await;
                let Some(s) = current() else { return };
                if ok != Ok(true) {
                    s.viewer.leave(&s);
                    state.set(Some(Err("viewer.replaced")));
                    return;
                }
            }
        }
    });
    let (reload, dismiss) = (s.clone(), s.clone());
    view()
        .size_full()
        .element_ref(&v.focus)
        .focusable(true)
        .bg(|| color("paper"))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .p(px(6.))
                .child(
                    text(label)
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(|| color("ink-1")),
                )
                .child(button(tr("viewer.reload"), move || {
                    reload.viewer.generation.update(|g| *g = g.wrapping_add(1))
                }))
                .child(button(tr("viewer.close"), move || close(&dismiss))),
        )
        .child(dynamic(move || {
            let (pic, stamp) = match state.get() {
                Some(Ok(data)) => data,
                value => {
                    return view()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .p(px(12.))
                        .child(
                            text(tr(value.and_then(Result::err).unwrap_or("viewer.loading")))
                                .text_color(|| color("ink-2")),
                        );
                }
            };
            let fullscreen = s.clone();
            let insert = s.clone();
            let enlarged = pic.clone();
            view()
                .flex_1()
                .min_h(px(0.))
                .child(canvas(
                    pic,
                    move || {
                        expand(&fullscreen, enlarged.clone());
                    },
                    surface::Canvas::Preview,
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .p(px(6.))
                        .child(button(tr("viewer.insert"), move || {
                            if let Err(key) = link::insert(&insert, stamp, generation) {
                                notice.set(key)
                            }
                        }))
                        .child(
                            text(move || {
                                tr(if notice.get().is_empty() {
                                    "viewer.hint"
                                } else {
                                    notice.get()
                                })
                            })
                            .text_color(|| color("ink-2"))
                            .text_size(px(font_size("meta"))),
                        ),
                )
        }))
}
