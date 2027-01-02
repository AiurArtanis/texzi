//! Writing templates live in local settings. A preview owns no editor selection
//! and can issue just one structural change against the captured target.
use super::*;
use crate::{i18n::text as tr, tab_transfer::Token};
use nsh_base::editor::ExternalSelections;
use serde::{Deserialize, Serialize};
mod model;
use model::{Form, name_ok};
pub(super) const PANEL: &str = "writing-templates";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    id: Token,
    root: Option<PathBuf>,
    name: String,
    body: String,
}
#[derive(Clone, PartialEq)]
struct Entry {
    key: String,
    label: String,
    body: String,
    saved: Option<Saved>,
}
fn catalog(shell: &Shell) -> Vec<Entry> {
    let root = shell.root.get();
    let rows = shell.settings.writing_templates::<Saved>();
    let mut ids = HashMap::new();
    let mut names = HashMap::new();
    for row in &rows {
        *ids.entry(row.id.as_str()).or_insert(0) += 1;
        *names.entry((&row.root, &row.name)).or_insert(0) += 1;
    }
    let mut options = Vec::new();
    for library in [true, false] {
        for row in &rows {
            if library != row.root.is_some()
                || (library && row.root != root)
                || !name_ok(&row.name)
                || Token::parse(row.id.as_str()).is_none()
                || ids[row.id.as_str()] != 1
                || names[&(&row.root, &row.name)] != 1
            {
                continue;
            }
            options.push(Entry {
                key: row.id.as_str().into(),
                label: format!(
                    "{} · {}",
                    row.name,
                    tr(if library {
                        "templates.library"
                    } else {
                        "templates.personal"
                    })
                ),
                body: row.body.clone(),
                saved: Some(row.clone()),
            });
        }
    }
    for key in ["meeting", "week", "reading"] {
        options.push(Entry {
            key: key.into(),
            label: format!(
                "{} · {}",
                tr(&format!("templates.{key}")),
                tr("templates.builtin")
            ),
            // Locale strings use the catalog's single-brace parameter syntax.
            body: tr(&format!("templates.{key}Body"))
                .replace('{', "{{")
                .replace('}', "}}"),
            saved: None,
        });
    }
    options
}
pub(super) fn items(shell: &Shell) -> Vec<nsh_base::CommandItem> {
    let item = |key: &str, label: String| {
        nsh_base::CommandItem::new(format!("template:{key}"), label)
            .keywords(["template", "模板"])
            .group(tr("templates.title"))
    };
    let mut rows = catalog(shell)
        .into_iter()
        .map(|e| item(&e.key, e.label))
        .collect::<Vec<_>>();
    rows.push(item("personal", tr("templates.addPersonal").into()));
    if shell.root.get().is_some() {
        rows.push(item("library", tr("templates.addLibrary").into()));
    }
    rows
}

struct Target {
    doc: Weak<Document>,
    selection: FocusSelection,
    range: Range<usize>,
    path: Option<PathBuf>,
    root: Option<PathBuf>,
    title: String,
    second: bool,
}
impl Target {
    fn capture(shell: &Shell) -> Option<Self> {
        let doc = shell.current()?;
        let selection = doc.gate.capture_focus_selection()?;
        let snap = doc.gate.selection_view().snapshot().ok()?;
        let [(a, b)] = snap.selections.ranges.as_slice() else {
            return None;
        };
        if snap.rectangular
            || shell.quick_focus_origin.borrow().as_ref().is_some_and(|o| {
                o.second != shell.second_active.get()
                    || o.selection.as_ref() != Some(&selection)
                    || !o
                        .document
                        .upgrade()
                        .is_some_and(|original| Rc::ptr_eq(&original, &doc))
            })
        {
            return None;
        }
        let target = Self {
            doc: Rc::downgrade(&doc),
            selection,
            range: (*a).min(*b)..(*a).max(*b),
            path: doc.path.get(),
            root: shell.root.get(),
            title: doc.name(),
            second: shell.second_active.get(),
        };
        target.checked(shell)?;
        Some(target)
    }
    fn checked(&self, shell: &Shell) -> Option<Rc<Document>> {
        let doc = self.doc.upgrade()?;
        (self.second == shell.second_active.get()
            && self.root == shell.root.get()
            && Rc::ptr_eq(&doc, &shell.current()?)
            && doc.editable_body_ready()
            && doc.pending_mode.get().is_none()
            && doc.name() == self.title
            && doc.path.get() == self.path
            && !shell.modal.get()
            && !shell.handoff_pending.get()
            && !shell.settings_active()
            && !doc.controls.open()
            && doc.gate.capture_focus_selection()? == self.selection)
            .then_some(doc)
    }
    fn insert(&self, shell: &Shell, text: String) -> Option<()> {
        let doc = self.checked(shell)?;
        let view = doc.gate.selection_view();
        let snap = view.snapshot().ok()?;
        snap.rope.get_byte_slice(self.range.clone())?;
        let end = self.range.start + text.len();
        let after = ExternalSelections {
            ranges: vec![(end, end)],
            primary: 0,
        };
        if doc.displayed_rich() {
            let mut next = snap.rope.to_string();
            next.replace_range(self.range.clone(), &text);
            if !doc.gate.can_project_draft(&next, &after) {
                return None;
            }
        }
        self.checked(shell)?;
        view.edit_scoped(
            snap.revision,
            snap.view_epoch,
            vec![(self.range.clone(), text)],
            after,
            texzi_document::InputKind::Structural,
        )
        .ok()?;
        view.notify();
        Some(())
    }
}

enum Task {
    Save { root: Option<PathBuf>, body: String },
    Fill { entry: Entry, form: Form },
}
struct Session {
    target: Target,
    task: Task,
}
pub(super) struct State {
    current: Signal<Option<Rc<Session>>>,
    pub(super) composing: Signal<bool>,
}
impl State {
    pub(super) fn new() -> Self {
        Self {
            current: signal_with(None, SignalEquals::Never),
            composing: signal(false),
        }
    }
    fn active(&self, shell: &Shell, session: &Rc<Session>) -> bool {
        shell.panel.get_untracked() == PANEL
            && self
                .current
                .with_untracked(|s| s.as_ref().is_some_and(|c| Rc::ptr_eq(c, session)))
    }
}
pub(super) fn install(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = weak.upgrade() else { return };
        if shell.panel.get() != PANEL && shell.templates.current.with_untracked(Option::is_some) {
            shell.templates.current.set(None);
            shell.templates.composing.set(false);
        }
    });
}

fn prepare(shell: &Shell, key: &str) -> Option<Session> {
    let target = Target::capture(shell)?;
    let task = match key {
        "personal" | "library" => {
            let root = if key == "library" {
                Some(target.root.clone()?)
            } else {
                None
            };
            let snap = target
                .checked(shell)?
                .gate
                .selection_view()
                .snapshot()
                .ok()?;
            if target.range.len() > 64 * 1024 {
                return None;
            }
            let body = snap.rope.get_byte_slice(target.range.clone())?.to_string();
            Form::parse(&body, &target.title, crate::local_time::today())?;
            Task::Save { root, body }
        }
        _ => {
            let entry = catalog(shell).into_iter().find(|e| e.key == key)?;
            let mut form = Form::parse(&entry.body, &target.title, crate::local_time::today())?;
            if entry.saved.is_none() {
                for field in &mut form.fields {
                    *field = tr(&format!("templates.{field}")).into();
                }
            }
            Task::Fill { entry, form }
        }
    };
    Some(Session { target, task })
}
pub(super) fn run(shell: &Rc<Shell>, key: &str) {
    if shell.panel_composing() {
        return;
    }
    let session = prepare(shell, key);
    shell.hide_quick();
    if let Some(session) = session {
        batch(|| {
            shell.templates.current.set(Some(Rc::new(session)));
            shell.templates.composing.set(false);
            shell.panel.set(PANEL.into());
        });
    } else {
        shell.notice.set(tr("templates.invalid").into());
        shell.restore_editor_focus();
    }
}

fn apply(shell: &Rc<Shell>, session: &Rc<Session>, values: &[String], remove: bool) -> Option<()> {
    if !shell.templates.active(shell, session) || shell.templates.composing.get() {
        return None;
    }
    session.target.checked(shell)?;
    match &session.task {
        Task::Save { root, body } => {
            let name = values.first()?.trim();
            if remove || !name_ok(name) {
                return None;
            }
            let new = Saved {
                id: Token::random().ok()?,
                root: root.clone(),
                name: name.into(),
                body: body.clone(),
            };
            if !shell
                .settings
                .edit_writing_templates::<Saved>(|rows| {
                    if rows
                        .iter()
                        .any(|old| old.root == new.root && old.name == new.name)
                    {
                        return false;
                    }
                    rows.push(new);
                    true
                })
                .ok()?
            {
                return None;
            }
            shell.notice.set(tr("templates.saved").into());
        }
        Task::Fill { entry, form } => {
            if !catalog(shell).contains(entry) {
                return None;
            }
            if remove {
                let old = entry.saved.as_ref()?;
                if !shell
                    .settings
                    .edit_writing_templates::<Saved>(|rows| {
                        let Some(i) = rows.iter().position(|r| r == old) else {
                            return false;
                        };
                        rows.remove(i);
                        true
                    })
                    .ok()?
                {
                    return None;
                }
                shell.notice.set(tr("templates.removed").into());
            } else {
                session.target.insert(shell, form.render(values, false)?)?;
            }
        }
    }
    shell.close_panel();
    Some(())
}
pub(super) fn overlay(shell: Rc<Shell>, second: bool) -> impl IntoElement {
    dynamic(move || {
        if shell.panel.get() != PANEL {
            return None;
        }
        let current = shell.templates.current.get()?;
        (current.target.second == second || (!second && shell.split.get().is_none()))
            .then(|| panel(shell.clone(), current))
    })
}

fn action(label: &'static str, run: impl Fn() + 'static) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .accessibility_label(label)
        .min_h(px(30.))
        .px(px(10.))
        .rounded(px(7.))
        .border(border_width)
        .border_color(|| color("seam"))
        .bg(|| color("paper-subtle"))
        .app_class(CONTROL_STATES)
        .child(text(label).text_size(px(12.)))
        .on_press(move |_: &()| run())
}

fn panel(shell: Rc<Shell>, session: Rc<Session>) -> impl IntoElement {
    let (caption, fields, save, can_remove) = match &session.task {
        Task::Save { root, .. } => (
            tr(if root.is_some() {
                "templates.addLibrary"
            } else {
                "templates.addPersonal"
            })
            .to_string(),
            vec![tr("templates.name").into()],
            true,
            false,
        ),
        Task::Fill { entry, form } => (
            entry.label.clone(),
            form.fields.clone(),
            false,
            entry.saved.is_some(),
        ),
    };
    let values = signal(vec![String::new(); fields.len()]);
    let composing = shell.templates.composing;
    let error = signal(false);
    let mut form = view()
        .gap(px(6.))
        .child(text(caption).font_weight(FontWeight::SEMIBOLD))
        .child(
            text(session.target.title.clone())
                .text_size(px(12.))
                .text_color(|| color("ink-2")),
        );
    for (i, label) in fields.into_iter().enumerate() {
        let (change, a) = (shell.clone(), session.clone());
        let (ime, b) = (shell.clone(), session.clone());
        let label = format!("{}. {label}", i + 1);
        form = form.child(text(label.clone()).text_size(px(12.))).child(
            form_input()
                .label(label)
                .auto_focus(i == 0)
                .value(move || values.with(|v| v[i].clone()))
                .on_change(move |value: &str| {
                    if change.templates.active(&change, &a) {
                        values.update(|v| v[i] = value.into());
                        error.set(false);
                    }
                })
                .on_composition_change(move |event: &Composition| {
                    if ime.templates.active(&ime, &b) {
                        composing.set(event.composing)
                    }
                }),
        );
    }
    let preview = session.clone();
    let (ok, target) = (shell.clone(), session.clone());
    let (cancel, cancel_session) = (shell.clone(), session.clone());
    let mut actions = view()
        .flex_row()
        .flex_wrap()
        .gap(px(6.))
        .child(
            action(
                tr(if save {
                    "templates.save"
                } else {
                    "templates.insert"
                }),
                move || {
                    if apply(&ok, &target, &values.get_untracked(), false).is_none() {
                        error.set(true)
                    }
                },
            )
            .disabled(move || {
                composing.get() || values.with(|v| v.iter().any(|s| s.trim().is_empty()))
            }),
        )
        .child(action(tr("common.cancel"), move || {
            if !composing.get() && cancel.templates.active(&cancel, &cancel_session) {
                cancel.close_panel()
            }
        }));
    if can_remove {
        let prompted = signal(false);
        actions = actions.child(dynamic(move || {
            let (shell, session) = (shell.clone(), session.clone());
            let confirm = prompted.get();
            action(
                tr(if confirm {
                    "templates.confirmRemove"
                } else {
                    "templates.remove"
                }),
                move || {
                    if confirm {
                        if apply(&shell, &session, &[], true).is_none() {
                            error.set(true)
                        }
                    } else {
                        prompted.set(true)
                    }
                },
            )
            .disabled(move || composing.get())
        }));
    }
    let form = form
        .child(text(tr("templates.preview")).font_weight(FontWeight::SEMIBOLD))
        .child(
            view()
                .bg(|| color("paper-subtle"))
                .rounded(px(7.))
                .p(px(8.))
                .child(text(move || match &preview.task {
                    Task::Save { body, .. } => body.clone(),
                    Task::Fill { form, .. } => values
                        .with(|v| form.render(v, true))
                        .unwrap_or_else(|| tr("templates.invalid").to_string()),
                })),
        )
        .child(when(
            move || error.get(),
            || text(tr("templates.stale")).text_color(|| color("error-fg")),
        ))
        .child(actions);
    view()
        .absolute()
        .top(px(36.))
        .bottom(px(8.))
        .left(px(8.))
        .right(px(8.))
        .items_center()
        .z_index(4)
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .w(px(500.))
                .max_w(relative(1.))
                .max_h(relative(1.))
                .min_h(px(0.))
                .role(AccessibilityRole::Group)
                .label(tr("templates.title"))
                .rounded(px(12.))
                .bg(|| color("paper"))
                .border(border_width)
                .border_color(|| color("seam"))
                .child(
                    scroll()
                        .min_h(px(0.))
                        .max_h(relative(1.))
                        .child(view().p(px(14.)).child(form)),
                ),
        )
}
