pub(super) mod log;

use super::{EditorApi, RichEditorApi, SPOTLIGHT_PANEL, Shell, language_picker};
use crate::origami::{center_action, color, local_glass_description, local_glass_surface, metric};
use nsh_base::rich_editor::tables::is_table;
use nsh_core::{
    AccessibilityRole, EllipsizeMode, LiveRegion, PointerEvents,
    element::{ScrollEvent, Spawned, scroll, set_timeout},
    prelude::*,
    time::{Instant, now},
};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

const FILE_ERROR: &str = "workbench.file-error";
const FILE_TTL: Duration = Duration::from_secs(6);
pub(super) const READING: &str = "reading.approximate";
const READING_TTL: Duration = Duration::from_secs(5);
const EDGE: f32 = 12.0;
const CARET_CLEARANCE: f32 = 96.0;
const REOPEN_CLEARANCE: f32 = 8.0;
const BODY_PREVIEW_LINES: u32 = 3;
const TRANSIENT_BACKLOG_LIMIT: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Severity {
    Info,
    Success,
    Warning,
    Error,
}

impl Severity {
    fn lifetime(self, actionable: bool) -> Option<Duration> {
        match self {
            Self::Info => Some(Duration::from_millis(4500)),
            Self::Success => Some(Duration::from_millis(3500)),
            Self::Warning if !actionable => Some(Duration::from_millis(7000)),
            Self::Warning | Self::Error => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Info => crate::i18n::text("notifications.information"),
            Self::Success => crate::i18n::text("notifications.success"),
            Self::Warning => crate::i18n::text("notifications.warning"),
            Self::Error => crate::i18n::text("notifications.error"),
        }
    }

    fn tone(self) -> &'static str {
        match self {
            Self::Info => "iris",
            Self::Success => "success-fg",
            Self::Warning => "warning-fg",
            Self::Error => "error-fg",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Info => "info-help",
            Self::Success => "check-confirm",
            Self::Warning => "warning-draft",
            Self::Error => "error-octagon",
        }
    }
}

pub(crate) struct Action {
    label: crate::i18n::Message,
    run: Box<dyn Fn()>,
}

impl Action {
    pub(crate) fn new(label: impl Into<crate::i18n::Message>, run: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            run: Box::new(run),
        }
    }
}

struct Notice {
    severity: Severity,
    key: &'static str,
    scope: Option<PathBuf>,
    title: crate::i18n::Message,
    body: crate::i18n::Message,
    action: Option<Action>,
}

impl Notice {
    fn can_trim_from_backlog(&self) -> bool {
        self.severity != Severity::Error && self.action.is_none()
    }
}

struct Entry {
    id: u64,
    notice: Rc<Notice>,
    count: u32,
    expanded: bool,
    hovered: bool,
    focused: bool,
    remaining: Option<Duration>,
    deadline: Option<Instant>,
}

#[derive(Clone, Default, PartialEq)]
struct Presentation {
    single_reading: bool,
    visible: Vec<u64>,
    layout: Vec<u64>,
    overflow: usize,
    collapsed: bool,
    all: usize,
    detail: Vec<(u64, u32, bool)>,
    countdowns: Vec<(u64, Option<Instant>, Option<Duration>)>,
}

#[derive(Default)]
struct Queue {
    entries: Vec<Entry>,
    next_id: u64,
    limit: usize,
    obscured: bool,
    browse_from: Option<u64>,
}

impl Queue {
    fn insert(&mut self, notice: Notice) {
        if (notice.severity == Severity::Error || notice.scope.is_some())
            && let Some(existing) = self.entries.iter_mut().find(|entry| {
                entry.notice.severity == notice.severity
                    && entry.notice.key == notice.key
                    && entry.notice.scope == notice.scope
                    && entry.notice.title == notice.title
                    && entry.notice.body == notice.body
            })
        {
            existing.count = existing.count.saturating_add(1);
            return;
        }
        if notice.can_trim_from_backlog()
            && self
                .entries
                .iter()
                .filter(|entry| entry.notice.can_trim_from_backlog())
                .count()
                >= TRANSIENT_BACKLOG_LIMIT
        {
            let visible = self.visible_range();
            let Some((replaceable, _)) = self.entries.iter().enumerate().find(|(index, entry)| {
                !visible.contains(index) && entry.notice.can_trim_from_backlog()
            }) else {
                return;
            };
            self.entries.remove(replaceable);
        }
        self.next_id += 1;
        self.entries.push(Entry {
            id: self.next_id,
            count: 1,
            expanded: false,
            hovered: false,
            focused: false,
            remaining: if notice.key == FILE_ERROR {
                Some(FILE_TTL)
            } else if notice.key == READING {
                Some(READING_TTL)
            } else {
                notice.severity.lifetime(notice.action.is_some())
            },
            deadline: None,
            notice: Rc::new(notice),
        });
    }

    fn expire(&mut self, at: Instant) {
        self.entries
            .retain(|entry| entry.deadline.is_none_or(|deadline| deadline > at));
    }

    fn visible_range(&self) -> Range<usize> {
        let len = self.entries.len();
        let newest = len.saturating_sub(self.limit);
        let start = self
            .browse_from
            .and_then(|id| self.entries.iter().position(|entry| entry.id >= id))
            .map_or(newest, |start| start.min(newest));
        start..(start + self.limit).min(len)
    }

    fn browse(&mut self) {
        if self.limit != 0 && self.entries.len() > self.limit {
            let start = self.visible_range().start;
            // Step toward older cards, then return to the live end.
            self.browse_from =
                (start > 0).then(|| self.entries[start.saturating_sub(self.limit)].id);
        }
    }

    fn restore_deadlines(&mut self, at: Instant) {
        if self.entries.len() <= self.limit {
            self.browse_from = None;
        }
        let range = self.visible_range();
        for (index, entry) in self.entries.iter_mut().enumerate() {
            let visible = !self.obscured && range.contains(&index);
            if !visible {
                entry.hovered = false;
                entry.focused = false;
            }
            if visible && !entry.hovered && !entry.focused {
                if entry.deadline.is_none() {
                    entry.deadline = entry.remaining.map(|remaining| at + remaining);
                }
            } else if let Some(deadline) = entry.deadline.take() {
                entry.remaining = Some(deadline.saturating_duration_since(at));
            }
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.entries.iter().filter_map(|entry| entry.deadline).min()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.browse_from = None;
    }

    fn remove(&mut self, id: u64) -> Option<Rc<Notice>> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        let entry = self.entries.remove(index);
        Some(entry.notice)
    }

    fn state(&self) -> Presentation {
        let page = &self.entries[self.visible_range()];
        let layout: Vec<_> = page.iter().map(|entry| entry.id).collect();
        Presentation {
            single_reading: self.entries.len() == 1 && self.entries[0].notice.key == READING,
            visible: if self.obscured {
                Vec::new()
            } else {
                layout.clone()
            },
            layout,
            overflow: self.entries.len() - page.len(),
            collapsed: self.obscured || self.limit == 0,
            all: self.entries.len(),
            countdowns: page
                .iter()
                .filter(|e| matches!(e.notice.key, FILE_ERROR | READING))
                .map(|e| (e.id, e.deadline, e.remaining))
                .collect(),
            detail: page
                .iter()
                .map(|entry| (entry.id, entry.count, entry.expanded))
                .collect(),
        }
    }
}

pub(crate) struct Center {
    history: log::History,
    owner: Owner,
    queue: RefCell<Queue>,
    muted: RefCell<Vec<(&'static str, PathBuf)>>,
    display: Signal<Presentation>,
    timer: RefCell<Option<Spawned<()>>>,
    scheduled: Cell<Option<Instant>>,
    generation: Cell<u64>,
}

impl Center {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self {
            owner: Owner::current(),
            history: log::History::new(),
            queue: RefCell::new(Queue::default()),
            muted: RefCell::new(Vec::new()),
            display: signal(Presentation::default()),
            timer: RefCell::new(None),
            scheduled: Cell::new(None),
            generation: Cell::new(0),
        })
    }

    // Never append a reading hint to notification history. Queue IDs isolate
    // close events and timers from a later restore, even on the same document.
    pub(super) fn reading_hint(self: &Rc<Self>) {
        self.change(|q| {
            q.entries.retain(|e| e.notice.key != READING);
            q.insert(Notice {
                key: READING,
                scope: None,
                severity: Severity::Warning,
                title: crate::i18n::Message::Resource("reading.approximateTitle"),
                body: crate::i18n::Message::Resource(READING),
                action: None,
            });
        });
    }

    #[cfg(test)]
    pub(super) fn reading_body(&self) -> String {
        self.queue
            .borrow()
            .entries
            .iter()
            .find(|e| e.notice.key == READING)
            .map(|e| e.notice.body.render())
            .unwrap_or_default()
    }

    /// A press on the card of `key` that is under way, whatever happens to the
    /// card before it arrives.
    #[cfg(test)]
    pub(super) fn press_under_way(&self, key: &str) -> Option<Rc<dyn Fn()>> {
        let queue = self.queue.borrow();
        let card = queue.entries.iter().rev().find(|e| e.notice.key == key)?;
        let notice = card.notice.clone();
        notice.action.as_ref()?;
        Some(Rc::new(move || (notice.action.as_ref().unwrap().run)()))
    }

    pub(super) fn file_error(self: &Rc<Self>, title: &str, message: &str) {
        self.log_error(title);
        self.post(FILE_ERROR, Severity::Error, title, message, None);
    }

    pub(crate) fn post(
        self: &Rc<Self>,
        key: &'static str,
        severity: Severity,
        title: impl Into<crate::i18n::Message>,
        body: impl Into<crate::i18n::Message>,
        action: Option<Action>,
    ) {
        self.log_notice(key, severity);
        self.change(|queue| {
            queue.insert(Notice {
                key,
                severity,
                scope: None,
                title: title.into(),
                body: body.into(),
                action,
            })
        });
    }

    pub(super) fn post_scoped_warning(
        self: &Rc<Self>,
        key: &'static str,
        scope: PathBuf,
        title: impl Into<crate::i18n::Message>,
        body: impl Into<crate::i18n::Message>,
    ) {
        self.log_notice(key, Severity::Warning);
        if self.muted.borrow().iter().any(|(kind, path)| {
            *kind == key && path.as_os_str().eq_ignore_ascii_case(scope.as_os_str())
        }) {
            return;
        }
        let owner = Rc::downgrade(self);
        let path = scope.clone();
        let action = Action::new(crate::i18n::Message::Resource("folders.mute"), move || {
            if let Some(center) = owner.upgrade() {
                center.muted.borrow_mut().push((key, path.clone()));
            }
        });
        self.change(|queue| {
            queue.insert(Notice {
                key,
                severity: Severity::Warning,
                scope: Some(scope),
                title: title.into(),
                body: body.into(),
                action: Some(action),
            })
        });
    }

    fn change<T>(self: &Rc<Self>, edit: impl FnOnce(&mut Queue) -> T) -> T {
        let at = now();
        let (result, display, deadline) = {
            let mut queue = self.queue.borrow_mut();
            queue.expire(at);
            let result = edit(&mut queue);
            queue.restore_deadlines(at);
            (result, queue.state(), queue.next_deadline())
        };
        self.schedule(deadline);
        self.display.set(display);
        result
    }

    fn schedule(self: &Rc<Self>, deadline: Option<Instant>) {
        if self.scheduled.replace(deadline) == deadline {
            return;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.cancel();
        }
        if let Some(deadline) = deadline {
            let weak = Rc::downgrade(self);
            let delay = deadline.saturating_duration_since(now());
            let timer = self.owner.run(|| {
                set_timeout(delay, move || {
                    let Some(center) = weak.upgrade() else { return };
                    if center.generation.get() == generation {
                        center.timer.borrow_mut().take();
                        center.scheduled.set(None);
                        center.change(|_| ());
                    }
                })
            });
            self.timer.replace(Some(timer));
        }
    }

    fn set_presentation(self: &Rc<Self>, limit: usize, obscured: bool) {
        let unchanged = {
            let queue = self.queue.borrow();
            queue.limit == limit && queue.obscured == obscured
        };
        if !unchanged {
            self.change(|queue| {
                queue.limit = limit;
                queue.obscured = obscured;
            });
        }
    }

    fn update_entry(self: &Rc<Self>, id: u64, edit: impl FnOnce(&mut Entry)) {
        self.change(|queue| {
            if let Some(entry) = queue.entries.iter_mut().find(|entry| entry.id == id) {
                edit(entry);
            }
        });
    }

    pub(super) fn dismiss_source(self: &Rc<Self>, key: &'static str) {
        if self
            .queue
            .borrow()
            .entries
            .iter()
            .any(|entry| entry.notice.key == key)
        {
            self.change(|queue| queue.entries.retain(|entry| entry.notice.key != key));
        }
    }

    fn activate(self: &Rc<Self>, id: u64) {
        if self.is_visible(id)
            && let Some(notice) = self.change(|queue| queue.remove(id))
            && let Some(action) = &notice.action
        {
            (action.run)();
        }
    }

    fn is_visible(&self, id: u64) -> bool {
        self.display
            .with_untracked(|state| state.visible.contains(&id))
    }

    fn notice(&self, id: u64) -> Option<Rc<Notice>> {
        self.queue
            .borrow()
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.notice.clone())
    }
}

fn lane_width(width: f32) -> f32 {
    (width - 2.0 * EDGE).clamp(0.0, 360.0)
}

fn capacity(width: f32) -> usize {
    if width < 480.0 { 2 } else { 3 }
}

fn caret_covered(window_width: f32, x_right: f32, top: f32, height: f32) -> bool {
    height - top <= CARET_CLEARANCE && x_right >= window_width - EDGE - lane_width(window_width)
}

enum Avoidance {
    None,
    Required,
    Caret {
        line: Bounds<Points>,
        near_bottom: bool,
    },
}

fn avoidance(shell: &Shell, width: f32) -> Avoidance {
    // Spotlight's full-window scrim covers this lane. Suspend the queue
    // until its cards can be seen and used again.
    if shell
        .panel
        .with(|panel| matches!(panel.as_str(), language_picker::PANEL | SPOTLIGHT_PANEL))
    {
        return Avoidance::Required;
    }
    let Some(doc) = shell.current() else {
        return Avoidance::None;
    };
    if doc.gate.busy() {
        return Avoidance::Required;
    }
    let rich = doc.displayed_rich();
    if doc.editing_focus.get() != Some(rich) {
        return Avoidance::None;
    }
    let bounds = if rich {
        doc.rich_reference.api::<RichEditorApi>().and_then(|api| {
            let height = api.paragraph_viewport()?.2;
            let state = api.selection_state();
            let head = state.selection().resolved_head();
            let session = doc.gate.session();
            let local = session.coords_at_pos(head.pos)?;
            let mut line = session.page_coords_at_pos(head.pos)?;
            line.size.width = line.size.width.max(px(1.0));
            let top = (local.top() - api.viewport_scroll_origin()).0;
            let viewport = bounds(
                point(line.left(), line.top() - px(top)),
                size(line.size.width, px(height)),
            );
            // The rich editor can locate a caret in a clipped table column.
            // Apply the same containing table viewports as its pointer hit test.
            let page_origin = line.origin - local.origin;
            let line = (1..=head.depth)
                .filter(|&depth| is_table(head.node(depth)))
                .filter_map(|depth| session.table_viewport(head.before(depth)))
                .fold(line.intersect(&viewport), |line, clip| {
                    line.intersect(&(clip + page_origin))
                });
            Some((line, top, height))
        })
    } else {
        doc.reference.api::<EditorApi>().and_then(|api| {
            let (caret, height) = api.caret_viewport_bounds()?;
            let page_origin = caret.page_bounds.origin - caret.bounds.origin;
            let (left, right) = api.text_viewport_span()?;
            let viewport = bounds(
                page_origin + point(px(left), px(0.0)),
                size(px(right - left), px(height)),
            );
            Some((
                caret.page_bounds.intersect(&viewport),
                caret.bounds.top().0,
                height,
            ))
        })
    };
    match bounds {
        Some((line, top, height)) if !line.is_empty() => Avoidance::Caret {
            line,
            near_bottom: caret_covered(width, line.right().0, top, height),
        },
        Some(_) => Avoidance::None,
        // Keep the previous protective fallback while a visible caret is
        // known only in local editor coordinates.
        None if doc.viewport_caret_top().is_some() => Avoidance::Required,
        None => Avoidance::None,
    }
}

#[derive(Clone, Default, PartialEq)]
struct LayerGeometry {
    stack: Option<Bounds<Points>>,
    viewport: Option<Bounds<Points>>,
    scroll: Point<Points>,
    cards: Vec<(u64, Bounds<Points>)>,
    capsule: Option<Bounds<Points>>,
}

impl LayerGeometry {
    fn overlaps(&self, line: Bounds<Points>, state: &Presentation) -> Option<bool> {
        let stack = self.stack?;
        let viewport = self.viewport? + stack.origin;
        let clip = viewport.intersect(&stack);
        for id in &state.layout {
            let (_, card) = self.cards.iter().find(|(key, _)| key == id)?;
            let visible = (*card + viewport.origin - self.scroll).intersect(&clip);
            if !visible.is_empty() && visible.intersects(&line) {
                return Some(true);
            }
        }
        if state.overflow != 0 {
            let capsule = (self.capsule? + stack.origin).intersect(&stack);
            return Some(!capsule.is_empty() && capsule.intersects(&line));
        }
        Some(false)
    }
}

fn update_geometry(geometry: Signal<LayerGeometry>, edit: impl FnOnce(&mut LayerGeometry)) {
    if let Some(mut current) = untracked(|| geometry.try_get()) {
        edit(&mut current);
        let _ = geometry.try_set(current);
    }
}

fn small_action(display: Signal<Presentation>) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .min_h(px(24.0))
        .px(px(6.0))
        .disabled(move || display.with(|state| state.collapsed))
}

fn card(
    center: Rc<Center>,
    id: u64,
    notice: Rc<Notice>,
    geometry: Signal<LayerGeometry>,
) -> impl IntoElement {
    let file_error = notice.key == FILE_ERROR;
    let actions = file_error.then(|| {
        let copy = center.clone();
        let dismiss = center.clone();
        let value = notice.body.render();
        let copy_label = crate::i18n::text("notifications.copyDetails");
        let close_label = crate::i18n::text("common.close");
        view()
            .flex_row()
            .justify_end()
            .gap(px(6.))
            .child(
                small_action(center.display)
                    .accessibility_label(copy_label)
                    .child(text(copy_label))
                    .on_press(move |_: &()| {
                        if !copy.is_visible(id) {
                            return;
                        }
                        let result = nsh_core::element::set_clipboard(value.clone());
                        let owner = copy.clone();
                        copy.owner.run(move || {
                            spawn(async move {
                                if !matches!(
                                    result.await,
                                    nsh_core::element::ClipboardWrite::Written
                                ) {
                                    owner.post(
                                        "clipboard-failed",
                                        Severity::Warning,
                                        crate::i18n::text("large.clipboardDidNotConfirmTheCopy"),
                                        "",
                                        None,
                                    );
                                }
                            })
                        });
                    }),
            )
            .child(
                small_action(center.display)
                    .accessibility_label(close_label)
                    .child(text(close_label))
                    .on_press(move |_: &()| {
                        if dismiss.is_visible(id) {
                            dismiss.change(|q| q.remove(id));
                        }
                    }),
            )
    });
    let reading = notice.key == READING;
    let ttl = if reading { READING_TTL } else { FILE_TTL };
    let fraction = signal(1.0);
    let countdown = (file_error || reading).then(|| {
        let display = center.display;
        let clock =
            computed(move || display.with(|p| p.countdowns.iter().find(|t| t.0 == id).copied()));
        effect(move || {
            if nsh_core::element::reduce_motion() {
                return;
            }
            let Some((_, deadline, remaining)) = clock.get() else {
                return;
            };
            let Some(end) = deadline else {
                fraction.set(remaining.unwrap_or_default().as_secs_f32() / ttl.as_secs_f32());
                return;
            };
            spawn(async move {
                loop {
                    let _ = nsh_core::element::next_frame().await;
                    if clock.try_get().flatten().and_then(|t| t.1) != Some(end) {
                        break;
                    }
                    let left = end.saturating_duration_since(now());
                    if !fraction.try_set((left.as_secs_f32() / ttl.as_secs_f32()).clamp(0., 1.))
                        || left.is_zero()
                    {
                        break;
                    }
                }
            });
        });
        view()
            .absolute()
            .left(px(0.))
            .bottom(px(0.))
            .h(px(2.5))
            .w(move || {
                relative(if reading && nsh_core::element::reduce_motion() {
                    0.
                } else {
                    fraction.get()
                })
            })
            .bg(move || color(if reading { "warning-fg" } else { "error-fg" }))
            .pointer_events(PointerEvents::None)
            .accessible(false)
    });
    let focus = element_ref();
    let hover_in = center.clone();
    let hover_out = center.clone();
    let focus_in = center.clone();
    let focus_out = center.clone();
    let dismiss = center.clone();
    let expand = center.clone();
    let action_center = center.clone();
    let display = center.display;
    let details = computed(move || {
        display.with(|state| {
            state
                .detail
                .iter()
                .find(|item| item.0 == id)
                .map_or((1, false), |item| (item.1, item.2))
        })
    });
    focus.on_focus_in(move || focus_in.update_entry(id, |entry| entry.focused = true));
    focus.on_focus_out(move || focus_out.update_entry(id, |entry| entry.focused = false));
    cleanup(move || {
        update_geometry(geometry, |frames| {
            frames.cards.retain(|(key, _)| *key != id)
        });
    });

    let severity = notice.severity;
    let title = notice.title.render();
    let title_label = crate::i18n::format(
        "notice.title",
        &[("severity", &severity.label()), ("title", &title)],
    );
    let dismiss_label = crate::i18n::format("notice.dismiss", &[("title", &title)]);
    let body = notice.body.render();
    let needs_details = signal(false);
    let action = notice.action.as_ref().map(|action| {
        small_action(display)
            .accessibility_label(action.label.render())
            .child(text(action.label.render()))
            .on_press(move |_: &()| action_center.activate(id))
    });
    let close = small_action(display)
        .accessibility_label(dismiss_label)
        .child(text("×"))
        .on_press(move |_: &()| {
            if dismiss.is_visible(id) {
                dismiss.change(|queue| queue.remove(id));
            }
        });

    view()
        .element_ref(&focus)
        .relative()
        .flex_shrink_0()
        .w_full()
        .min_w(px(0.0))
        .flex_col()
        .p(px(10.0))
        .gap(px(4.0))
        .test_id("texzi.notifications.card")
        .role(AccessibilityRole::Alert)
        .accessible(true)
        .on_layout(move |frame: &Bounds<Points>| {
            update_geometry(geometry, |layout| {
                if let Some((_, existing)) = layout.cards.iter_mut().find(|(key, _)| *key == id) {
                    *existing = *frame;
                } else {
                    layout.cards.push((id, *frame));
                }
            });
        })
        .label(title_label)
        .accessibility_description(body.clone())
        .accessibility_live_region(move || {
            if display.with(|state| state.collapsed) {
                LiveRegion::None
            } else if severity == Severity::Error {
                LiveRegion::Assertive
            } else {
                LiveRegion::Polite
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            hover_in.update_entry(id, |entry| entry.hovered = true)
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            hover_out.update_entry(id, |entry| entry.hovered = false)
        })
        .when(file_error, |v| {
            v.rounded(px(10.))
                .border(px(1.))
                .border_color(|| color("error-fg"))
                .overflow_hidden()
        })
        .child(local_glass_surface(px(if file_error { 10. } else { 12. })))
        .child(
            view()
                .absolute()
                .left_0()
                .top(px(5.0))
                .bottom(px(5.0))
                .w(px(3.0))
                .rounded(px(1.5))
                .bg(move || color(severity.tone()))
                .pointer_events(PointerEvents::None),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().text_color(move || color(severity.tone())).child(
                    crate::origami_icons::glyph(
                        if reading {
                            "info-help"
                        } else {
                            severity.icon()
                        },
                        if reading { 16. } else { 14. },
                    ),
                ))
                .child(
                    text(title.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_color(move || color(if reading { "warning-fg" } else { "ink-1" })),
                )
                .child(reading.then(|| {
                    text(move || {
                        let paused = display
                            .with(|p| p.countdowns.iter().any(|t| t.0 == id && t.1.is_none()));
                        if paused {
                            crate::i18n::text("reading.paused").to_owned()
                        } else if nsh_core::element::reduce_motion() {
                            crate::i18n::text("reading.automatic").to_owned()
                        } else {
                            let seconds = (fraction.get() * ttl.as_secs_f32()).ceil() as u32;
                            crate::i18n::format("reading.countdown", &[("seconds", &seconds)])
                        }
                    })
                    .text_size(px(10.5))
                    .number_of_lines(1)
                    .text_color(|| color("muted-readable"))
                }))
                .child(when(
                    move || details.get().0 > 1,
                    move || {
                        text(move || format!("×{}", details.get().0)).text_color(|| color("ink-1"))
                    },
                ))
                .child(close),
        )
        .child((!body.is_empty()).then(|| {
            let body_end = body.trim_end().encode_utf16().count();
            let content = text(body.clone())
                .accessible(true)
                .label(body)
                .text_color(local_glass_description("ink-1"))
                .number_of_lines(move || {
                    if details.get().1 {
                        0
                    } else {
                        BODY_PREVIEW_LINES
                    }
                })
                .text_overflow(EllipsizeMode::Tail);
            if severity == Severity::Error {
                content.on_text_layout(move |geometry| {
                    let lines = geometry.lines();
                    // Use the body's own layout. While clamped, its last line
                    // ends at the last source offset covered by the preview.
                    let preview_lines = BODY_PREVIEW_LINES as usize;
                    let overflow = lines
                        .get(preview_lines - 1)
                        .is_some_and(|line| (line.end as usize) < body_end);
                    if needs_details.get_untracked() != overflow {
                        needs_details.set(overflow);
                    }
                })
            } else {
                content
            }
        }))
        .child(when(
            move || needs_details.get(),
            move || {
                let expand = expand.clone();
                small_action(display)
                    .child(text(move || {
                        if details.get().1 {
                            crate::i18n::text("notifications.hideDetails")
                        } else {
                            crate::i18n::text("notifications.showDetails")
                        }
                    }))
                    .on_press(move |_: &()| {
                        if expand.is_visible(id) {
                            expand.update_entry(id, |entry| entry.expanded = !entry.expanded);
                        }
                    })
            },
        ))
        .child(action)
        .child(actions)
        .child(countdown)
}

fn clear_button(center: Rc<Center>, title: &'static str) -> impl IntoElement {
    small_action(center.display)
        .accessibility_label(title)
        .child(text(title).number_of_lines(1))
        .on_press(move |_: &()| {
            if !center.display.with_untracked(|state| state.collapsed) {
                center.change(Queue::clear);
            }
        })
}

pub(super) fn layer(shell: Rc<Shell>) -> impl IntoElement {
    let center = shell.notifications.clone();
    let display = center.display;
    let geometry = signal(LayerGeometry::default());
    let bounds_shell = shell.clone();
    let client = computed(move || (bounds_shell.content_width(), bounds_shell.content_height()));
    let previously_covered = Cell::new(false);
    let sync = center.clone();
    effect(move || {
        let (width, _) = client.get();
        let placement = display.with(|state| {
            if state.all == 0 {
                previously_covered.set(false);
                return (0, false);
            }
            match avoidance(&shell, width) {
                Avoidance::Required => (0, false),
                Avoidance::None => {
                    previously_covered.set(false);
                    (capacity(width), false)
                }
                Avoidance::Caret { line, near_bottom } => {
                    let line = if previously_covered.get() {
                        line.dilate(px(REOPEN_CLEARANCE))
                    } else {
                        line
                    };
                    let occupied = if line.right().0 <= width - EDGE - lane_width(width) {
                        Some(false)
                    } else if state.layout.is_empty() {
                        None
                    } else {
                        geometry.with(|geometry| geometry.overlaps(line, state))
                    };
                    if let Some(occupied) = occupied {
                        previously_covered.set(occupied);
                    }
                    (capacity(width), near_bottom || occupied.unwrap_or(true))
                }
            }
        });
        sync.set_presentation(placement.0, placement.1);
    });

    let rows = computed(move || display.with(|state| state.layout.clone()));
    let row_center = center.clone();
    let overflow = computed(move || {
        display.with(|state| {
            if state.layout.is_empty() {
                0
            } else {
                state.overflow
            }
        })
    });
    let collapsed = computed(move || display.with(|state| state.collapsed));
    view()
        .test_id("texzi.notifications.stack")
        .absolute()
        .right(px(EDGE))
        .bottom(move || {
            px(if display.with(|p| p.single_reading) {
                36_f32.max(metric("status"))
            } else {
                metric("status") + EDGE
            })
        })
        .w(move || px(lane_width(client.get().0)))
        .max_h(move || px((client.get().1 - metric("status") - EDGE * 2.0).max(0.0)))
        .z_index(8)
        // Keep the prospective expanded frames measurable during a caret
        // retreat. Unmounting this page would erase the collision geometry.
        .style_when(move || collapsed.get(), |style| style.invisible())
        .accessibility_elements_hidden(move || collapsed.get())
        .pointer_events(move || {
            if collapsed.get() {
                PointerEvents::None
            } else {
                PointerEvents::BoxNone
            }
        })
        .on_layout(move |frame: &Bounds<Points>| {
            update_geometry(geometry, |layout| layout.stack = Some(*frame));
        })
        .flex_col()
        .gap(px(8.0))
        .child(when(
            move || !rows.get().is_empty(),
            move || {
                let row_center = row_center.clone();
                cleanup(move || {
                    update_geometry(geometry, |layout| {
                        layout.viewport = None;
                        layout.scroll = Point::default();
                    });
                });
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .on_layout(move |frame: &Bounds<Points>| {
                        update_geometry(geometry, |layout| layout.viewport = Some(*frame));
                    })
                    .on_scroll(move |event: &ScrollEvent| {
                        update_geometry(geometry, |layout| layout.scroll = event.offset);
                    })
                    .child(view().flex_col().gap(px(8.0)).child(each(
                        move || rows.get(),
                        |id| *id,
                        move |id, _| {
                            let current = id.get_untracked();
                            row_center.notice(current).map(|notice| {
                                let center = row_center.clone();
                                crate::i18n::chrome(move || {
                                    card(center.clone(), current, notice.clone(), geometry)
                                })
                            })
                        },
                    )))
            },
        ))
        .child(when(
            move || overflow.get() > 0,
            move || {
                let browse = center.clone();
                cleanup(move || update_geometry(geometry, |layout| layout.capsule = None));
                view()
                    .test_id("texzi.notifications.overflow")
                    .on_layout(move |frame: &Bounds<Points>| {
                        update_geometry(geometry, |layout| layout.capsule = Some(*frame));
                    })
                    .relative()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .px(px(8.0))
                    .gap(px(6.0))
                    .child(local_glass_surface(px(12.0)))
                    .child(crate::origami_icons::glyph("bell-notice", 14.0))
                    .child(
                        small_action(display)
                            .test_id("texzi.notifications.browse")
                            .flex_1()
                            .min_w(px(0.0))
                            .justify_start()
                            .accessibility_label(move || {
                                Some(SharedString::from(crate::i18n::format(
                                    "notice.more",
                                    &[("count", &overflow.get())],
                                )))
                            })
                            .accessibility_hint(crate::i18n::text(
                                "notifications.browseHiddenNotifications",
                            ))
                            .child(
                                text(move || {
                                    crate::i18n::format(
                                        "notice.more",
                                        &[("count", &overflow.get())],
                                    )
                                })
                                .number_of_lines(1),
                            )
                            .on_press(move |_: &()| {
                                if !browse.display.with_untracked(|state| state.collapsed) {
                                    browse.change(Queue::browse);
                                }
                            }),
                    )
                    .child(clear_button(
                        center.clone(),
                        crate::i18n::text("notifications.clearAll"),
                    ))
            },
        ))
}

pub(super) fn status_badge(center: Rc<Center>) -> impl IntoElement {
    let display = center.display;
    let count = computed(move || display.with(|state| if state.collapsed { state.all } else { 0 }));
    when(
        move || count.get() != 0,
        move || {
            view()
                .test_id("texzi.notifications.collapsed")
                .accessible(true)
                .label(move || crate::i18n::format("notice.hidden", &[("count", &count.get())]))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(crate::origami_icons::glyph("bell-notice", 14.0))
                .child(
                    text(move || crate::i18n::format("notice.count", &[("count", &count.get())]))
                        .number_of_lines(1),
                )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_base::editor::{EditorPosition, EditorRange, EditorSelection, ExternalDocument};
    use nsh_core::{
        ApproxTextEngine, Command, Core, MountItem, NodeId, Op, TextEngine,
        element::{JsEvent, Root, RustCall, RustOp, ToJs},
        platform::Os,
        time::Clock,
    };
    use std::{
        collections::{HashMap, HashSet},
        time::SystemTime,
    };

    fn notice(severity: Severity, title: &str, body: &str, action: Option<Action>) -> Notice {
        Notice {
            severity,
            key: "fixture",
            scope: None,
            title: title.into(),
            body: body.into(),
            action,
        }
    }

    #[test]
    fn overlap_checks_the_clipped_cards_and_overflow_capsule() {
        let frame = |x, y, width, height| bounds(point(px(x), px(y)), size(px(width), px(height)));
        let state = Presentation {
            layout: vec![5, 6],
            overflow: 1,
            ..Default::default()
        };
        let geometry = LayerGeometry {
            stack: Some(frame(588.0, 210.0, 360.0, 392.0)),
            viewport: Some(frame(0.0, 0.0, 360.0, 362.0)),
            scroll: point(px(0.0), px(140.0)),
            cards: vec![
                (5, frame(0.0, 0.0, 360.0, 100.0)),
                (6, frame(0.0, 108.0, 360.0, 100.0)),
            ],
            capsule: Some(frame(0.0, 368.0, 360.0, 24.0)),
        };
        let left_group = frame(400.0, 228.0, 2.0, 22.0);
        let clipped_out = frame(700.0, 180.0, 2.0, 20.0);
        let overlapping = frame(700.0, 228.0, 2.0, 22.0);
        let near_edge = frame(700.0, 282.0, 2.0, 20.0);
        let capsule = frame(700.0, 584.0, 2.0, 20.0);
        assert_eq!(geometry.overlaps(left_group, &state), Some(false));
        assert_eq!(geometry.overlaps(clipped_out, &state), Some(false));
        assert_eq!(geometry.overlaps(overlapping, &state), Some(true));
        assert_eq!(geometry.overlaps(near_edge, &state), Some(false));
        assert_eq!(
            geometry.overlaps(near_edge.dilate(px(REOPEN_CLEARANCE)), &state),
            Some(true)
        );
        assert_eq!(geometry.overlaps(capsule, &state), Some(true));
    }

    #[test]
    fn occlusion_retains_the_layout_page_and_pauses_its_existing_deadline() {
        let start = now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut queue = Queue {
            limit: 2,
            ..Default::default()
        };
        queue.insert(notice(Severity::Error, "original error", "details", None));
        queue.insert(notice(Severity::Info, "info", "body", None));
        queue.insert(notice(Severity::Error, "new error", "body", None));
        queue.browse();
        queue.entries[0].expanded = true;
        queue.restore_deadlines(start);
        let expanded = queue.state();
        assert_eq!(expanded.visible, [1, 2]);
        assert_eq!(queue.next_deadline(), Some(at(4500)));

        queue.obscured = true;
        queue.restore_deadlines(at(1000));
        let covered = queue.state();
        assert!(covered.visible.is_empty());
        assert_eq!(covered.layout, expanded.layout);
        assert_eq!(covered.detail, expanded.detail);
        assert_eq!(queue.next_deadline(), None);
        queue.expire(at(9999));

        queue.obscured = false;
        queue.restore_deadlines(at(10000));
        assert_eq!(queue.state().visible, expanded.visible);
        assert_eq!(queue.state().detail, expanded.detail);
        assert_eq!(queue.next_deadline(), Some(at(13500)));
    }

    #[test]
    fn queued_reading_hint_follows_the_current_language_without_reposting() {
        use crate::i18n::{Language, text};
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let locale = global::<Language>();
        let center = Center::new();
        center.reading_hint();
        let id = center.queue.borrow().entries[0].id;
        let notice = center.notice(id).unwrap();
        let original = notice.title.render();
        locale.set(Language::English);
        assert_ne!(notice.title.render(), original);
        assert_eq!(notice.title.render(), text("reading.approximateTitle"));
        assert_eq!(notice.body.render(), text(READING));
        assert_eq!(center.queue.borrow().entries[0].id, id);
        locale.set(Language::Chinese);
        assert_eq!(notice.title.render(), original);
    }

    #[test]
    fn reading_hint_pauses_and_stale_close_cannot_remove_a_new_hint() {
        let start = now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut q = Queue {
            limit: 3,
            ..Default::default()
        };
        let hint = || {
            let mut n = notice(Severity::Warning, "reading", "detail", None);
            n.key = READING;
            n
        };
        q.insert(hint());
        assert!(q.state().single_reading);
        q.restore_deadlines(start);
        assert_eq!(q.next_deadline(), Some(at(5)));
        q.entries[0].hovered = true;
        q.restore_deadlines(at(2));
        q.expire(at(12));
        q.entries[0].hovered = false;
        q.restore_deadlines(at(12));
        assert_eq!(q.next_deadline(), Some(at(15)));
        let old = q.entries[0].id;
        q.remove(old);
        q.insert(hint());
        q.restore_deadlines(at(14));
        q.remove(old);
        q.expire(at(15));
        assert_eq!(q.next_deadline(), Some(at(19)));
        q.expire(at(19));
        assert!(q.entries.is_empty());
        q.insert(hint());
        q.insert(notice(Severity::Error, "saved", "detail", None));
        assert!(!q.state().single_reading);
    }

    #[test]
    fn file_errors_resume_the_unused_six_seconds_while_other_errors_persist() {
        let start = now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut queue = Queue {
            limit: 3,
            ..Default::default()
        };
        let mut file = notice(Severity::Error, "file", "detail", None);
        file.key = FILE_ERROR;
        queue.insert(file);
        queue.insert(notice(Severity::Error, "save", "detail", None));
        queue.restore_deadlines(start);
        assert_eq!(queue.next_deadline(), Some(at(6)));
        queue.entries[0].hovered = true;
        queue.restore_deadlines(at(2));
        assert_eq!(queue.next_deadline(), None);
        queue.entries[0].hovered = false;
        queue.restore_deadlines(at(10));
        assert_eq!(queue.next_deadline(), Some(at(14)));
        queue.expire(at(14));
        assert_eq!(queue.entries.len(), 1);
        assert_ne!(queue.entries[0].notice.key, FILE_ERROR);
    }

    #[test]
    fn lifetimes_pause_while_hovered_focused_or_covered_and_resume_at_the_same_age() {
        let start = now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut queue = Queue {
            limit: 3,
            ..Default::default()
        };
        queue.insert(notice(Severity::Info, "info", "", None));
        queue.insert(notice(Severity::Success, "success", "", None));
        queue.insert(notice(Severity::Warning, "warning", "", None));
        queue.restore_deadlines(start);
        assert_eq!(queue.next_deadline(), Some(at(3500)));
        assert_eq!(queue.entries[0].deadline, Some(at(4500)));
        assert_eq!(queue.entries[2].deadline, Some(at(7000)));
        queue.entries[1].hovered = true;
        queue.restore_deadlines(at(1000));
        queue.entries[1].focused = true;
        queue.entries[1].hovered = false;
        queue.restore_deadlines(at(2000));
        assert_eq!(
            queue.entries[1].remaining,
            Some(Duration::from_millis(2500))
        );
        queue.limit = 0;
        queue.restore_deadlines(at(3000));
        assert_eq!(queue.next_deadline(), None);
        assert!(queue.state().collapsed);
        assert!(!queue.entries[1].focused);
        queue.expire(at(30_000));
        queue.limit = 3;
        queue.restore_deadlines(at(30_000));
        assert_eq!(queue.next_deadline(), Some(at(31_500)));
        queue.expire(at(31_500));
        assert_eq!(queue.state().visible, [2, 3]);
        queue.expire(at(32_500));
        assert_eq!(queue.state().visible, [3]);
        queue.expire(at(34_000));
        assert!(queue.state().visible.is_empty());
    }

    #[test]
    fn error_deduplication_and_actionable_overflow_preserve_existing_persistent_entries() {
        let mut queue = Queue {
            limit: 2,
            ..Default::default()
        };
        queue.insert(notice(Severity::Error, "source", "same", None));
        queue.insert(notice(Severity::Error, "source", "same", None));
        queue.insert(notice(Severity::Error, "source", "different", None));
        queue.insert(notice(
            Severity::Warning,
            "warning",
            "",
            Some(Action::new("retry", || {})),
        ));
        queue.restore_deadlines(now());
        assert_eq!(
            queue
                .entries
                .iter()
                .map(|entry| entry.count)
                .collect::<Vec<_>>(),
            [2, 1, 1]
        );
        assert_eq!(queue.state().visible, [2, 3]);
        assert_eq!(queue.state().overflow, 1);
        assert_eq!(queue.next_deadline(), None);
        assert_eq!(queue.entries[0].count, 2);
        assert!(queue.entries[2].notice.action.is_some());
        assert!(queue.remove(3).is_some());
        assert!(queue.remove(3).is_none());
        queue.clear();
        assert_eq!(queue.state().all, 0);
    }

    #[test]
    fn overlap_depends_on_active_caret_vertical_and_horizontal_positions() {
        assert_eq!(lane_width(335.0), 311.0);
        assert_eq!(lane_width(960.0), 360.0);
        assert_eq!((capacity(335.0), capacity(960.0)), (2, 3));
        assert!(caret_covered(960.0, 589.0, 305.0, 400.0));
        assert!(!caret_covered(960.0, 587.0, 305.0, 400.0));
        assert!(!caret_covered(960.0, 589.0, 303.0, 400.0));
    }

    #[test]
    fn a_full_persistent_backlog_keeps_new_errors_and_actionable_warnings() {
        let mut queue = Queue {
            limit: 2,
            ..Default::default()
        };
        for number in 0..TRANSIENT_BACKLOG_LIMIT {
            queue.insert(notice(
                Severity::Error,
                &format!("error {number}"),
                "",
                None,
            ));
        }
        queue.insert(notice(Severity::Error, "new error", "keep", None));
        queue.insert(notice(
            Severity::Warning,
            "new warning",
            "keep",
            Some(Action::new("retry", || {})),
        ));
        queue.restore_deadlines(now());
        assert_eq!(queue.entries.len(), TRANSIENT_BACKLOG_LIMIT + 2);
        let previous = TRANSIENT_BACKLOG_LIMIT as u64;
        assert_eq!(queue.state().visible, [previous + 1, previous + 2]);
        assert_eq!(queue.state().overflow, TRANSIENT_BACKLOG_LIMIT);
        assert_eq!(queue.next_deadline(), None);
        for id in 1..=previous + 2 {
            assert!(
                queue.remove(id).is_some(),
                "entry {id} must be individually dismissible"
            );
        }
        assert_eq!((queue.state().all, queue.state().overflow), (0, 0));
    }

    #[test]
    fn transient_backlog_pressure_trims_only_waiting_weak_notices() {
        let mut queue = Queue {
            limit: 2,
            ..Default::default()
        };
        for number in 0..TRANSIENT_BACKLOG_LIMIT {
            queue.insert(notice(Severity::Info, &format!("weak {number}"), "", None));
        }
        queue.insert(notice(Severity::Error, "keep", "", None));
        let protected_id = queue.entries.last().unwrap().id;
        while queue.visible_range().start != 0 {
            queue.browse();
        }
        assert_eq!(queue.state().visible, [1, 2]);
        queue.insert(notice(Severity::Success, "new weak", "", None));
        assert_eq!(queue.entries.len(), TRANSIENT_BACKLOG_LIMIT + 1);
        assert_eq!(queue.state().overflow, TRANSIENT_BACKLOG_LIMIT - 1);
        assert_eq!(queue.state().visible, [1, 2]);
        assert!(queue.entries.iter().any(|entry| entry.id == protected_id));
        assert!(queue.entries.iter().all(|entry| entry.id != 3));
        queue.browse();
        assert_eq!(queue.state().visible, [protected_id, protected_id + 1]);
    }

    thread_local! {
        static MOUNTED: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    }

    #[component]
    fn NotificationWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_blank();
        MOUNTED.with(|fixture| fixture.replace(Some(shell.clone())));
        super::super::render_shell(shell)
    }

    #[component]
    fn SplitNotificationWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        let body = "A notification collision is measured here.\n".repeat(32);
        let left = shell.add_with_mode(NativeView::fixture(&body), None, Some(false));
        shell
            .mount_split(&left, false)
            .expect("split source editor");
        MOUNTED.with(|fixture| fixture.replace(Some(shell.clone())));
        super::super::render_shell(shell)
    }

    #[component]
    fn WideTableNotificationWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        let introduction = "A paragraph before the table.\n\n".repeat(8);
        let headers = (1..=11)
            .map(|n| format!("QA-COLUMN-{n:02}"))
            .collect::<Vec<_>>();
        let body = format!(
            "{introduction}| {} |\n| {} |\n| {} |\n\nFollowing paragraph.\n",
            headers.join(" | "),
            ["---"; 11].join(" | "),
            ["data"; 11].join(" | "),
        );
        let left = shell.add_with_mode(
            NativeView::fixture(&body),
            Some("notification-wide-table.md".into()),
            Some(true),
        );
        shell.mount_split(&left, false).expect("split editor");
        MOUNTED.with(|fixture| fixture.replace(Some(shell.clone())));
        super::super::render_shell(shell)
    }

    fn inspect<E: TextEngine, T: 'static>(
        core: &mut Core<E>,
        revise_or_read: impl FnOnce() -> T + 'static,
    ) -> T {
        let value = Rc::new(RefCell::new(None));
        let result = value.clone();
        core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                result.replace(Some(revise_or_read()));
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .unwrap();
        value
            .take()
            .expect("the mounted notification callback completed")
    }

    #[test]
    fn mounted_quick_scan_limit_warns_once_per_root_without_replacing_status() {
        use crate::quick_open::{Candidate, ScanLimits, ScanReport};
        use std::sync::{Arc, atomic::AtomicBool};

        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let viewport = size(px(960.0), px(640.0));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(ApproxTextEngine, viewport);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: viewport,
            ..Default::default()
        });
        core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
        let mut mounted = Mounted::default();
        settle(&mut core, &mut mounted);
        let shell = MOUNTED.with(|slot| slot.take().unwrap());
        let original_id = inspect(&mut core, {
            let shell = shell.clone();
            move || {
                let first = PathBuf::from("first-scan-root");
                let second = PathBuf::from("second-scan-root");
                let report = |root: &PathBuf| ScanReport {
                    limited: true,
                    files: vec![Candidate {
                        path: root.join("kept.md"),
                        display: "kept.md".into(),
                    }],
                    ..Default::default()
                };
                let limits = ScanLimits::default();
                shell.root.set(Some(first.clone()));
                shell.panel.set("files".into());
                shell.notice.set("现有状态消息".into());
                shell.quick_scanning.set(true);
                let job = Arc::new(AtomicBool::new(false));
                let stale = Arc::new(AtomicBool::new(true));
                shell.quick_cancel.replace(Some(job.clone()));

                shell.finish_quick_scan(first.clone(), &stale, limits, Ok(report(&first)));
                shell.finish_quick_scan(second.clone(), &job, limits, Ok(report(&second)));
                assert!(shell.quick_scanning.get());
                assert_eq!(shell.notifications.display.get().all, 0);

                shell.finish_quick_scan(first.clone(), &job, limits, Ok(report(&first)));
                assert!(!shell.quick_scanning.get());
                assert_eq!(shell.notice.get(), "现有状态消息");
                assert_eq!(shell.quick_notice.get().summary, "扫描结束 · 结果不完整");
                assert_eq!(shell.quick_files.get()[0].path, first.join("kept.md"));
                assert_eq!(shell.notifications.display.get().all, 1);
                let original_id = shell.notifications.queue.borrow().entries[0].id;

                let next = Arc::new(AtomicBool::new(false));
                shell.quick_cancel.replace(Some(next.clone()));
                shell.finish_quick_scan(first.clone(), &next, limits, Ok(report(&first)));
                assert_eq!(shell.notifications.display.get().all, 1);

                shell.root.set(Some(second.clone()));
                shell.quick_cancel.replace(Some(next.clone()));
                let mut with_read_error = report(&second);
                with_read_error.errors.push("fixture read error".into());
                shell.finish_quick_scan(second.clone(), &next, limits, Ok(with_read_error));
                assert_eq!(
                    shell.notice.get(),
                    "部分目录候选无法读取：fixture read error"
                );
                shell.panel.set(String::new());
                shell.quick_cancel.replace(Some(next.clone()));
                shell.finish_quick_scan(second.clone(), &next, limits, Ok(report(&second)));
                assert_eq!(shell.notifications.display.get().all, 2);
                shell.root.set(None);
                original_id
            }
        });
        settle(&mut core, &mut mounted);
        let same = shell.clone();
        let final_state = inspect(&mut core, move || same.notifications.display.get());
        assert_eq!(final_state.all, 2);
        assert_eq!(final_state.detail.len(), 2);
        assert_eq!(final_state.detail[0], (original_id, 2, false));
        assert_ne!(final_state.detail[1].0, original_id);
        assert_eq!(final_state.detail[1].1, 1);
        assert_eq!(mounted.cards.len(), 2);
        assert!(mounted.label("警告：目录扫描已达上限").is_some());
        assert!(mounted.texts.values().any(|text| text == "×2"));
        assert!(
            mounted
                .texts
                .values()
                .any(|text| text == "已达到目录扫描上限，部分结果未列出。")
        );
        inspect(&mut core, move || {
            let other = Center::new();
            shell.notifications.activate(original_id);
            shell.warn_scan_limit(PathBuf::from("FIRST-SCAN-root"));
            assert_eq!(shell.notifications.display.get().all, 1);
            let post = |center: &Rc<Center>, key| {
                center.post_scoped_warning(key, PathBuf::from("first-scan-root"), "test", "details")
            };
            post(&shell.notifications, "other");
            assert_eq!(shell.notifications.display.get().all, 2);
            post(&other, "quick-scan-limit");
            assert_eq!(other.display.get().all, 1);
        });
    }

    #[test]
    fn mounted_spotlight_defers_scan_warning_until_the_scrim_closes() {
        use crate::quick_open::{ScanLimits, ScanReport};
        use std::sync::{Arc, atomic::AtomicBool};

        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let viewport = size(px(960.0), px(640.0));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(ApproxTextEngine, viewport);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: viewport,
            ..Default::default()
        });
        core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
        let mut mounted = Mounted::default();
        settle(&mut core, &mut mounted);
        let shell = MOUNTED.with(|slot| slot.take().unwrap());
        let center = shell.notifications.clone();
        let info_id = inspect(&mut core, {
            let center = center.clone();
            move || {
                center.post("unrelated-info", Severity::Info, "已有提示", "", None);
                center.queue.borrow().entries[0].id
            }
        });
        settle(&mut core, &mut mounted);
        assert!(mounted.label("信息：已有提示").is_some());
        clock.advance_to(now() + Duration::from_secs(1));

        inspect(&mut core, {
            let shell = shell.clone();
            move || shell.run("texzi.navigation.spotlight")
        });
        settle(&mut core, &mut mounted);
        assert!(mounted.cards.is_empty());
        let (warning_id, summary) = inspect(&mut core, {
            let shell = shell.clone();
            move || {
                let root = PathBuf::from("notification-scan-fixture");
                shell.root.set(Some(root.clone()));
                for _ in 0..2 {
                    let job = Arc::new(AtomicBool::new(false));
                    shell.quick_cancel.replace(Some(job.clone()));
                    shell.finish_quick_scan(
                        root.clone(),
                        &job,
                        ScanLimits::default(),
                        Ok(ScanReport {
                            limited: true,
                            ..Default::default()
                        }),
                    );
                }
                let summary = shell.quick_notice.get().summary;
                // This fixture supplies the reports and leaves no directory
                // for Spotlight's background scanner.
                shell.root.set(None);
                let queue = shell.notifications.queue.borrow();
                (queue.entries[1].id, summary)
            }
        });
        assert_eq!(summary, "扫描结束 · 结果不完整");
        settle(&mut core, &mut mounted);
        clock.advance_to(now() + Duration::from_secs(10));
        settle(&mut core, &mut mounted);
        let paused = inspect(&mut core, {
            let center = center.clone();
            move || (center.display.get(), center.queue.borrow().next_deadline())
        });
        assert!(paused.0.collapsed && paused.0.visible.is_empty());
        assert_eq!(paused.0.all, 2);
        assert_eq!(paused.1, None);
        assert!(mounted.cards.is_empty());
        assert!(mounted.label("不再显示").is_none());

        let close = shell.clone();
        inspect(&mut core, move || close.close_panel());
        settle(&mut core, &mut mounted);
        let visible = inspect(&mut core, {
            let center = center.clone();
            move || center.display.get()
        });
        assert_eq!(visible.visible, [info_id, warning_id]);
        assert_eq!(
            visible.detail,
            [(info_id, 1, false), (warning_id, 2, false)]
        );
        assert!(mounted.label("警告：目录扫描已达上限").is_some());
        assert!(mounted.texts.values().any(|text| text == "×2"));

        clock.advance_to(now() + Duration::from_millis(3499));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 2);
        clock.advance_to(now() + Duration::from_millis(1));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 1);
        assert!(mounted.label("信息：已有提示").is_none());
        assert!(mounted.label("警告：目录扫描已达上限").is_some());
        clock.advance_to(now() + Duration::from_millis(3499));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 1);
        clock.advance_to(now() + Duration::from_millis(1));
        settle(&mut core, &mut mounted);
        // Unlike an ordinary seven-second warning, the scan warning has
        // an action. It must remain actionable after the previous deadline.
        assert_eq!(mounted.cards.len(), 1);
        assert!(mounted.label("警告：目录扫描已达上限").is_some());
        let mute = mounted
            .button_text("不再显示")
            .expect("visible scan mute button");
        assert_eq!(
            mounted.labels.get(&mute).map(String::as_str),
            Some("不再显示")
        );
        assert!(core.measure(mute).is_some());
        inspect(&mut core, move || {
            let queue = center.queue.borrow();
            let warning = queue.entries.iter().find(|e| e.id == warning_id).unwrap();
            assert!(warning.notice.action.is_some());
            assert!(warning.deadline.is_none());
        });
        assert!(core.component_event(mute, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut mounted);
        assert!(mounted.cards.is_empty());
        assert!(mounted.label("不再显示").is_none());

        // A repeat for the same root is suppressed. A plain warning in the
        // very same window remains visible for exactly seven seconds.
        inspect(&mut core, move || {
            shell.warn_scan_limit(PathBuf::from("notification-scan-fixture"));
            assert_eq!(shell.notifications.display.get().all, 0);
            shell
                .notifications
                .post("unrelated-warning", Severity::Warning, "普通警告", "", None);
        });
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 1);
        assert!(mounted.label("警告：普通警告").is_some());
        assert!(mounted.label("警告：目录扫描已达上限").is_none());
        clock.advance_to(now() + Duration::from_millis(6999));
        settle(&mut core, &mut mounted);
        assert!(mounted.label("警告：普通警告").is_some());
        clock.advance_to(now() + Duration::from_millis(1));
        settle(&mut core, &mut mounted);
        assert!(mounted.cards.is_empty());
    }

    #[derive(Default)]
    struct Mounted {
        stack: Option<NodeId>,
        overflow: Option<NodeId>,
        browse: Option<NodeId>,
        focus: Option<NodeId>,
        rich_table_scroll: Option<NodeId>,
        cards: HashSet<NodeId>,
        buttons: HashSet<NodeId>,
        parents: HashMap<NodeId, NodeId>,
        texts: HashMap<NodeId, String>,
        labels: HashMap<NodeId, String>,
    }

    impl Mounted {
        fn label(&self, label: &str) -> Option<NodeId> {
            self.labels
                .iter()
                .find_map(|(id, text)| (text == label).then_some(*id))
        }

        fn button_text(&self, title: &str) -> Option<NodeId> {
            self.texts.iter().find_map(|(&id, text)| {
                if text != title {
                    return None;
                }
                std::iter::successors(Some(id), |id| self.parents.get(id).copied())
                    .find(|id| self.buttons.contains(id))
            })
        }
    }

    fn settle<E: TextEngine>(core: &mut Core<E>, nodes: &mut Mounted) {
        for _ in 0..12 {
            core.run_component_tasks();
            core.run_frame(now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Insert { parent, child, .. } => {
                            nodes.parents.insert(child, parent);
                        }
                        MountItem::ViewProps { id, props } => {
                            if props.accessibility.role == AccessibilityRole::Button {
                                nodes.buttons.insert(id);
                            }
                            if let Some(label) = props.accessibility.label {
                                nodes.labels.insert(id, label.to_string());
                            }
                            match props.test_id.as_deref() {
                                Some("texzi.notifications.stack") => nodes.stack = Some(id),
                                Some("texzi.notifications.overflow") => nodes.overflow = Some(id),
                                Some("texzi.notifications.browse") => nodes.browse = Some(id),
                                Some("rich-editor-table-scroll") => {
                                    nodes.rich_table_scroll = Some(id);
                                }
                                Some("texzi.notifications.card") => {
                                    nodes.cards.insert(id);
                                }
                                _ => {}
                            }
                        }
                        MountItem::Text { id, text, .. } => {
                            nodes.texts.insert(id, text.text.to_string());
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                nodes.labels.insert(id, label.to_string());
                            } else {
                                nodes.labels.remove(&id);
                            }
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => nodes.focus = Some(id),
                        MountItem::Delete { id } => {
                            nodes.cards.remove(&id);
                            nodes.buttons.remove(&id);
                            nodes.parents.remove(&id);
                            nodes.texts.remove(&id);
                            nodes.labels.remove(&id);
                            if nodes.overflow == Some(id) {
                                nodes.overflow = None;
                            }
                            if nodes.browse == Some(id) {
                                nodes.browse = None;
                            }
                            if nodes.rich_table_scroll == Some(id) {
                                nodes.rich_table_scroll = None;
                            }
                        }
                        MountItem::Remove { id } => {
                            nodes.parents.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout
                        | EventKind::TextLayout
                        | EventKind::FocusIn
                        | EventKind::FocusOut),
                        data,
                    ) => {
                        core.component_event(id, kind, &data);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn mounted_left_rich_caret_behind_a_wide_table_clip_does_not_hide_a_right_card() {
        use crate::table_controls::cell_position;
        use nsh_core::tailwind::state::FOCUSED;
        use nsh_platform_windows::DWriteTextEngine;

        let viewport = size(px(960.0), px(640.0));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(DWriteTextEngine::default(), viewport);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: viewport,
            ..Default::default()
        });
        core.mount_root(&Root::new::<WideTableNotificationWorkbench>(|| ()));
        let mut mounted = Mounted::default();
        settle(&mut core, &mut mounted);
        let shell = MOUNTED.with(|slot| slot.take().expect("split workbench"));
        let left = inspect(&mut core, {
            let shell = shell.clone();
            move || shell.primary().unwrap()
        });
        let initial = left.source.snapshot().unwrap();
        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                shell.notifications.post(
                    "wide-table-overlap",
                    Severity::Error,
                    "Error by the table",
                    "The workspace error is still available.\n".repeat(18),
                    None,
                );
            }
        });
        settle(&mut core, &mut mounted);
        let expand = mounted
            .button_text("展开详情")
            .expect("long error can expand");
        assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut mounted);
        assert!(mounted.button_text("收起详情").is_some());
        let card = core.measure(*mounted.cards.iter().next().unwrap()).unwrap();
        let card = bounds(card.page, card.frame.size);
        let (target, table, scroll_to) = inspect(&mut core, {
            let left = left.clone();
            move || {
                let session = left.gate.session();
                let state = session.state();
                let doc = state.doc();
                let block = (0..doc.child_count())
                    .find(|&i| is_table(doc.child(i)))
                    .expect("wide table follows the introduction");
                let table = (0..block).map(|i| doc.child(i).node_size()).sum();
                let table_clip = session
                    .table_viewport(table)
                    .expect("measured table viewport");
                let (target, local) = (0..11)
                    .filter_map(|column| {
                        let target = cell_position(doc, block, 0, column)? + 1;
                        let local = session.coords_at_pos(target)?;
                        let page = session.page_coords_at_pos(target)?;
                        (local.left() > table_clip.right()
                            && page.left() > card.left()
                            && page.left() < card.right()
                            && page.bottom().min(card.bottom()) - page.top().max(card.top())
                                >= px(8.0))
                        .then_some((target, local))
                    })
                    .next()
                    .expect("a clipped left-table caret geometrically overlaps the right card");
                (target, table, local.left() - table_clip.left() - px(24.0))
            }
        });
        assert!(scroll_to > px(0.0));
        let scroll = mounted
            .rich_table_scroll
            .expect("left rich table scroll view");
        let report_scroll = |core: &mut Core<DWriteTextEngine>, x| {
            let offset = point(x, px(0.0));
            core.set_scroll_offset(scroll, offset, u32::MAX);
            assert!(core.component_event(scroll, EventKind::Scroll, &EventPayload::Scroll(offset)));
        };
        report_scroll(&mut core, scroll_to);
        settle(&mut core, &mut mounted);

        mounted.focus = None;
        inspect(&mut core, {
            let shell = shell.clone();
            let left = left.clone();
            move || {
                let api = left.rich_reference.api::<RichEditorApi>().unwrap();
                api.set_selection(target as u32, target as u32);
                shell.focus_group(1);
            }
        });
        settle(&mut core, &mut mounted);
        let sink = mounted.focus.expect("left rich input receives focus");
        core.set_states(sink, FOCUSED);
        assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
        settle(&mut core, &mut mounted);

        report_scroll(&mut core, px(0.0));
        settle(&mut core, &mut mounted);
        let after = inspect(&mut core, {
            let left = left.clone();
            let shell = shell.clone();
            move || {
                assert_eq!(left.editing_focus.get(), Some(true));
                let api = left.rich_reference.api::<RichEditorApi>().unwrap();
                let session = left.gate.session();
                assert_eq!(session.state().selection().head(), target);
                let local = session.coords_at_pos(target).unwrap();
                let page = session.page_coords_at_pos(target).unwrap();
                let table_clip = session.table_viewport(table).unwrap();
                assert!(local.left() > table_clip.right());
                assert!(page.left() > card.left() && page.left() < card.right());
                assert!(page.bottom().min(card.bottom()) - page.top().max(card.top()) >= px(8.0));
                assert!(
                    api.paragraph_viewport().unwrap().2 - api.viewport_caret_top().unwrap()
                        >= 120.0
                );
                shell.notifications.display.get()
            }
        });
        assert_eq!(after.visible, [1]);
        assert_eq!(after.detail, [(1, 1, true)]);
        assert!(mounted.button_text("收起详情").is_some());
        assert!(mounted.label("1 条通知暂时收起").is_none());
        let saved = left.source.snapshot().unwrap();
        assert_eq!(saved.revision, initial.revision);
        assert_eq!(saved.rope.to_string(), initial.rope.to_string());
    }

    #[test]
    fn mounted_tall_notice_yields_to_the_active_line_above_the_bottom_clearance() {
        use nsh_platform_windows::DWriteTextEngine;

        let viewport = size(px(960.0), px(640.0));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(DWriteTextEngine::default(), viewport);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: viewport,
            ..Default::default()
        });
        core.mount_root(&Root::new::<SplitNotificationWorkbench>(|| ()));
        let mut mounted = Mounted::default();
        settle(&mut core, &mut mounted);
        let shell = MOUNTED.with(|slot| slot.take().expect("split workbench"));
        let (left, right) = inspect(&mut core, {
            let shell = shell.clone();
            move || (shell.primary().unwrap(), shell.visible_split().unwrap())
        });
        let initial = left.source.snapshot().unwrap();
        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                shell.notifications.post(
                    "tall-activity",
                    Severity::Error,
                    "Tall error",
                    "The workspace error is still available.\n".repeat(18),
                    None,
                );
            }
        });
        settle(&mut core, &mut mounted);
        let expand = mounted
            .button_text("展开详情")
            .expect("long error can expand");
        assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut mounted);
        assert!(mounted.button_text("收起详情").is_some());
        let card = core.measure(*mounted.cards.iter().next().unwrap()).unwrap();
        let card_top = card.page.y.0;
        let card_bottom = card_top + card.frame.size.height.0;
        let card_left = card.page.x.0;
        let card_right = card_left + card.frame.size.width.0;

        let column = 30;
        let first = EditorPosition::new(0, column);
        let target = inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                let (caret, height) = api.caret_viewport_bounds().unwrap();
                let viewport_bottom =
                    caret.page_bounds.origin.y.0 - api.viewport_caret_top().unwrap() + height;
                let box_at = |position| {
                    api.range_bounds(EditorRange::new(position, position))[0].page_bounds
                };
                let first_box = box_at(first);
                assert!(card_top - (first_box.origin.y.0 + first_box.size.height.0) >= 8.0);
                (1..24)
                    .map(|line| EditorPosition::new(line, column))
                    .find(|&position| {
                        let line = box_at(position);
                        let y = line.origin.y.0;
                        let intersection =
                            (y + line.size.height.0).min(card_bottom) - y.max(card_top);
                        viewport_bottom - y >= 120.0
                            && intersection >= 8.0
                            && line.origin.x.0 > card_left
                            && line.origin.x.0 < card_right
                    })
                    .expect("a real visible right line overlaps the expanded card beyond 96 DIP")
            }
        });

        // Focus the left group at the same document position first. Its caret
        // lies outside the notification lane, although its line has the same Y.
        for (group, doc) in [(1, left.clone()), (2, right.clone())] {
            mounted.focus = None;
            inspect(&mut core, {
                let shell = shell.clone();
                let doc = doc.clone();
                move || {
                    doc.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .set_selections(vec![EditorSelection::caret(target)]);
                    shell.focus_group(group);
                }
            });
            settle(&mut core, &mut mounted);
            let focus = mounted
                .focus
                .expect("the actual source editor requests focus");
            assert!(core.component_event(focus, EventKind::Focus, &EventPayload::None));
            settle(&mut core, &mut mounted);
            let (x, y, row_height, from_bottom) = inspect(&mut core, move || {
                assert_eq!(doc.editing_focus.get(), Some(false));
                let api = doc.reference.api::<EditorApi>().unwrap();
                let (caret, height) = api.caret_viewport_bounds().unwrap();
                (
                    caret.page_bounds.origin.x.0,
                    caret.page_bounds.origin.y.0,
                    caret.page_bounds.size.height.0,
                    height - api.viewport_caret_top().unwrap(),
                )
            });
            assert!(from_bottom >= 120.0);
            assert!((y + row_height).min(card_bottom) - y.max(card_top) >= 8.0);
            if group == 1 {
                assert!(x < card_left);
                assert!(mounted.button_text("收起详情").is_some());
                assert!(mounted.label("1 条通知暂时收起").is_none());
            } else {
                assert!(x > card_left && x < card_right);
            }
        }

        let notice_state = |core: &mut Core<DWriteTextEngine>| {
            let shell = shell.clone();
            inspect(core, move || shell.notifications.display.get())
        };
        for _ in 0..2 {
            assert!(notice_state(&mut core).visible.is_empty());
            assert!(mounted.label("1 条通知暂时收起").is_some());
            settle(&mut core, &mut mounted);
        }

        inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                assert_eq!(api.selections(), [EditorSelection::caret(target)]);
                api.set_selections(vec![EditorSelection::caret(first)]);
            }
        });
        settle(&mut core, &mut mounted);
        let state = notice_state(&mut core);
        assert_eq!(state.visible, [1]);
        assert_eq!(state.detail, [(1, 1, true)]);
        assert!(mounted.button_text("收起详情").is_some());
        assert!(mounted.label("1 条通知暂时收起").is_none());
        let after = left.source.snapshot().unwrap();
        assert_eq!(after.revision, initial.revision);
        assert_eq!(after.rope.to_string(), initial.rope.to_string());
    }

    #[test]
    fn mounted_error_details_follow_directwrite_wrapping_and_scroll() {
        use super::super::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{AttributedText, TextEngine, TextLayout};
        use nsh_platform_windows::DWriteTextEngine;
        use std::sync::Arc;

        #[derive(Default)]
        struct DetailNodes {
            stack: Option<NodeId>,
            parents: HashMap<NodeId, NodeId>,
            buttons: HashSet<NodeId>,
            labels: HashMap<NodeId, Arc<str>>,
            texts: HashMap<NodeId, (Arc<AttributedText>, TextLayout, Size<Points>)>,
            scroll: HashMap<NodeId, Size<Points>>,
        }

        impl DetailNodes {
            fn update(&mut self, core: &mut Core<DWriteTextEngine>) {
                settle_layout(core, |item| match item {
                    MountItem::Insert { parent, child, .. } => {
                        self.parents.insert(child, parent);
                    }
                    MountItem::ViewProps { id, props } => {
                        if props.test_id.as_deref() == Some("texzi.notifications.stack") {
                            self.stack = Some(id);
                        }
                        if props.accessibility.role == AccessibilityRole::Button {
                            self.buttons.insert(id);
                        }
                        if let Some(label) = props.accessibility.label {
                            self.labels.insert(id, label);
                        }
                    }
                    MountItem::AccessibilityLabel { id, label } => {
                        if let Some(label) = label {
                            self.labels.insert(id, label);
                        } else {
                            self.labels.remove(&id);
                        }
                    }
                    MountItem::Text {
                        id,
                        text,
                        layout,
                        content,
                    } => {
                        self.texts.insert(id, (text, layout, content.size));
                    }
                    MountItem::ScrollContent { id, size } => {
                        self.scroll.insert(id, size);
                    }
                    MountItem::Delete { id } => {
                        self.parents.remove(&id);
                        self.texts.remove(&id);
                        self.buttons.remove(&id);
                        self.labels.remove(&id);
                        self.scroll.remove(&id);
                    }
                    MountItem::Remove { id } => {
                        self.parents.remove(&id);
                    }
                    _ => {}
                });
            }

            fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
                std::iter::successors(Some(id), |id| self.parents.get(id).copied())
            }

            fn in_stack(&self, id: NodeId) -> bool {
                self.ancestors(id).any(|parent| Some(parent) == self.stack)
            }

            fn body(&self, value: &str) -> &(Arc<AttributedText>, TextLayout, Size<Points>) {
                self.texts
                    .iter()
                    .find_map(|(id, entry)| {
                        (entry.0.text == value && self.in_stack(*id)).then_some(entry)
                    })
                    .expect("mounted notification text")
            }

            fn labeled(&self, title: &str) -> Option<NodeId> {
                self.labels
                    .iter()
                    .find_map(|(&id, label)| (label.as_ref() == title).then_some(id))
            }

            fn button(&self, title: &str) -> Option<NodeId> {
                let (&id, _) = self
                    .texts
                    .iter()
                    .find(|(id, entry)| entry.0.text == title && self.in_stack(**id))?;
                self.ancestors(id).find(|id| self.buttons.contains(id))
            }
        }

        let narrow = Size::new(px(335.0), px(400.0));
        let mut core = Core::new(DWriteTextEngine::default(), narrow);
        let engine = DWriteTextEngine::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: narrow,
            ..Default::default()
        });
        core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
        let mut nodes = DetailNodes::default();
        nodes.update(&mut core);
        let shell = MOUNTED.with(|slot| slot.take().unwrap());
        const EXPAND: &str = "展开详情";
        const COLLAPSE: &str = "收起详情";
        const SHORT: &str = "权限不足";
        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                shell
                    .notifications
                    .post("short", Severity::Error, "Short error", SHORT, None)
            }
        });
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(SHORT).1).len(), 1);
        assert!(nodes.button(EXPAND).is_none());

        let body = ["文".repeat(24), "磁".repeat(9), "请".repeat(9)].join("\n");
        assert!(body.chars().count() <= 50);
        assert_eq!(body.matches('\n').count(), 2);
        inspect(&mut core, {
            let shell = shell.clone();
            let body = body.clone();
            move || {
                shell
                    .notifications
                    .post("wrapped", Severity::Error, "Wrapped error", body, None)
            }
        });
        nodes.update(&mut core);
        let (mounted, layout, size) = nodes.body(&body);
        let mut full = mounted.as_ref().clone();
        full.max_lines = 0;
        let full_lines = engine.lines(&engine.layout(&engine.prepare(&full), *size));
        let visible = engine.lines(layout);
        eprintln!(
            "335 DIP body width={} source points={} explicit breaks=2 full lines={} visible lines={} visible end={:?}",
            size.width.0,
            body.chars().count(),
            full_lines.len(),
            visible.len(),
            visible.last().map(|line| line.end)
        );
        assert_eq!(full_lines.len(), 4);
        assert_eq!(visible.len(), 3);
        assert!(visible.last().unwrap().end < body.encode_utf16().count() as u32);

        let expand = nodes
            .button(EXPAND)
            .expect("the fourth rendered line needs a details button");
        assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(&body).1).len(), 4);
        let collapse = nodes.button(COLLAPSE).expect("details can be collapsed");
        assert!(core.component_event(collapse, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(&body).1).len(), 3);
        assert!(nodes.button(EXPAND).is_some());

        core.set_viewport(Size::new(px(960.0), px(400.0)));
        nodes.update(&mut core);
        let (_, layout, size) = nodes.body(&body);
        let wide_lines = engine.lines(layout);
        eprintln!(
            "960 DIP body width={} lines={} visible end={:?}",
            size.width.0,
            wide_lines.len(),
            wide_lines.last().map(|line| line.end)
        );
        assert_eq!(
            wide_lines.last().unwrap().end as usize,
            body.encode_utf16().count()
        );
        assert!(nodes.button(EXPAND).is_none());
        assert!(nodes.button(COLLAPSE).is_none());
        core.set_viewport(narrow);
        nodes.update(&mut core);
        assert!(nodes.button(EXPAND).is_some());

        let fitting = "i".repeat(60);
        inspect(&mut core, {
            let shell = shell.clone();
            let fitting = fitting.clone();
            move || {
                shell.notifications.change(Queue::clear);
                shell
                    .notifications
                    .post("fits", Severity::Error, "Fitting error", fitting, None);
            }
        });
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(&fitting).1).len(), 1);
        assert!(nodes.button(EXPAND).is_none());

        const THREE: &str = "保留草稿\n写入位置\n完成 😀  ";
        let units = THREE.encode_utf16().count();
        let meaningful_end = THREE.trim_end().encode_utf16().count();
        assert_eq!(units, THREE.chars().count() + 1);
        assert_eq!(meaningful_end + 2, units);
        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                shell
                    .notifications
                    .post("utf16", Severity::Error, "Three lines", THREE, None);
            }
        });
        nodes.update(&mut core);
        let three_lines = engine.lines(&nodes.body(THREE).1);
        assert_eq!(three_lines.len(), 3);
        let visible_end = three_lines.last().unwrap().end as usize;
        eprintln!(
            "three fitting lines with a surrogate pair: visible end={visible_end}, meaningful end={meaningful_end}, total={units}"
        );
        assert!((meaningful_end..=units).contains(&visible_end));
        assert!(nodes.button(EXPAND).is_none());
        assert!(nodes.button(COLLAPSE).is_none());

        let long = (1..=18)
            .map(|line| format!("通知详情第 {line} 行"))
            .collect::<Vec<_>>()
            .join("\n");
        inspect(&mut core, {
            let shell = shell.clone();
            let long = long.clone();
            move || {
                shell.notifications.change(Queue::clear);
                shell
                    .notifications
                    .post("long", Severity::Error, "Scrollable error", long, None);
            }
        });
        nodes.update(&mut core);
        let expand = nodes.button(EXPAND).unwrap();
        assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(&long).1).len(), 18);
        let collapse = nodes.button(COLLAPSE).unwrap();
        let (&scroller, extent) = nodes
            .scroll
            .iter()
            .find(|(id, _)| nodes.in_stack(**id))
            .unwrap();
        let viewport = core.measure(scroller).unwrap();
        let offset = extent.height - viewport.frame.size.height;
        assert!(offset > px(0.0));
        let before = core.measure(collapse).unwrap().page.y;
        core.set_scroll_offset(scroller, Point::new(px(0.0), offset), u32::MAX);
        nodes.update(&mut core);
        let after = core.measure(collapse).unwrap();
        eprintln!(
            "expanded notice scroll offset={} button y {} -> {}",
            offset.0, before.0, after.page.y.0
        );
        assert!(after.page.y < before);
        assert!(
            after.page.y + after.frame.size.height
                <= viewport.page.y + viewport.frame.size.height + px(1.0)
        );
        assert!(core.component_event(collapse, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        assert_eq!(engine.lines(&nodes.body(&long).1).len(), 3);

        inspect(&mut core, {
            let shell = shell.clone();
            move || {
                for number in 0..3 {
                    shell.notifications.post(
                        "newer",
                        Severity::Error,
                        format!("Newer error {number}"),
                        "",
                        None,
                    );
                }
            }
        });
        nodes.update(&mut core);
        let browse = nodes.labeled("还有 2 条通知").expect("narrow overflow");
        assert!(core.component_event(browse, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        let expand = nodes.button(EXPAND).expect("older detail after browsing");
        assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        let before_language = inspect(&mut core, {
            let shell = shell.clone();
            move || shell.notifications.display.get()
        });
        assert_eq!(before_language.visible.len(), 2);
        assert_eq!(before_language.overflow, 2);
        assert_eq!(engine.lines(&nodes.body(&long).1).len(), 18);

        let language = nodes
            .labeled("选择语言模式（当前：纯文本）")
            .expect("language button");
        assert!(core.component_event(language, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        let cancel_language = nodes.labeled("取消语言选择").expect("language dialog");
        assert!(nodes.button(COLLAPSE).is_none());
        assert!(nodes.labeled("4 条通知暂时收起").is_some());
        assert!(core.component_event(cancel_language, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        let after_language = inspect(&mut core, move || shell.notifications.display.get());
        assert!(
            after_language == before_language,
            "restore the same page, order and detail flags"
        );
        assert!(nodes.button(COLLAPSE).is_some());
        assert_eq!(engine.lines(&nodes.body(&long).1).len(), 18);
        eprintln!(
            "language cancel restored notification IDs {:?}, {} waiting, and 18 rendered detail lines",
            after_language.visible, after_language.overflow
        );

        let close = nodes.labeled("关闭通知：Scrollable error").unwrap();
        assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
        nodes.update(&mut core);
        assert!(nodes.labeled("错误：Scrollable error").is_none());
        assert!(nodes.labeled("还有 1 条通知").is_some());
        assert!(!core.component_event(close, EventKind::Press, &EventPayload::None));
    }

    #[test]
    fn mounted_notification_browse_reveals_the_persistent_action_and_starts_waiting_time() {
        for (width, limit) in [(960.0, 3), (335.0, 2)] {
            let clock = Clock::manual(SystemTime::UNIX_EPOCH);
            let _clock = clock.enter();
            let viewport = Size::new(px(width), px(400.0));
            let mut core = Core::new(ApproxTextEngine, viewport);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let _entered = runtime.enter();
            core.set_task_runtime(runtime.handle().clone());
            core.set_environment(Environment {
                os: Os::Windows,
                window: viewport,
                ..Default::default()
            });
            core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
            let mut mounted = Mounted::default();
            settle(&mut core, &mut mounted);
            let shell = MOUNTED.with(|slot| slot.take().unwrap());
            let calls = Rc::new(Cell::new(0));
            inspect(&mut core, {
                let shell = shell.clone();
                let calls = calls.clone();
                move || {
                    shell.notifications.post(
                        "older",
                        Severity::Warning,
                        "Earlier warning",
                        "",
                        Some(Action::new("Resolve earlier warning", move || {
                            calls.set(calls.get() + 1)
                        })),
                    );
                    shell.notifications.post(
                        "wait",
                        Severity::Info,
                        "Waiting information",
                        "",
                        None,
                    );
                    for number in 0..3 {
                        shell.notifications.post(
                            "newer",
                            Severity::Error,
                            format!("New error {number}"),
                            "",
                            None,
                        );
                    }
                }
            });
            settle(&mut core, &mut mounted);
            assert_eq!(mounted.cards.len(), limit);
            assert!(mounted.label("信息：Waiting information").is_none());
            clock.advance_to(now() + Duration::from_secs(10));
            settle(&mut core, &mut mounted);
            let browse = mounted
                .browse
                .expect("overflow provides a way to browse waiting notifications");
            assert!(mounted.label("全部清除").is_some());
            assert!(core.component_event(browse, EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut mounted);
            if mounted.label("警告：Earlier warning").is_none() {
                assert!(core.component_event(browse, EventKind::Press, &EventPayload::None));
                settle(&mut core, &mut mounted);
            }
            assert_eq!(mounted.cards.len(), limit);
            let info = mounted
                .label("信息：Waiting information")
                .expect("waiting information was retained");
            assert!(mounted.label("警告：Earlier warning").is_some());
            assert_eq!(calls.get(), 0);

            clock.advance_to(now() + Duration::from_secs(1));
            settle(&mut core, &mut mounted);
            let close_info = mounted.label("关闭通知：Waiting information").unwrap();
            core.set_states(close_info, nsh_core::tailwind::state::FOCUSED);
            settle(&mut core, &mut mounted);
            clock.advance_to(now() + Duration::from_secs(8));
            settle(&mut core, &mut mounted);
            assert_eq!(mounted.label("信息：Waiting information"), Some(info));
            core.set_states(close_info, 0);
            settle(&mut core, &mut mounted);
            clock.advance_to(now() + Duration::from_millis(3499));
            settle(&mut core, &mut mounted);
            assert_eq!(mounted.label("信息：Waiting information"), Some(info));
            clock.advance_to(now() + Duration::from_millis(1));
            settle(&mut core, &mut mounted);
            assert!(mounted.label("信息：Waiting information").is_none());

            let action = mounted
                .label("Resolve earlier warning")
                .expect("persistent warning remains actionable");
            assert!(core.component_event(action, EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut mounted);
            assert!(!core.component_event(action, EventKind::Press, &EventPayload::None));
            assert_eq!(calls.get(), 1);
            assert!(mounted.cards.len() <= limit);
        }
    }

    #[test]
    fn mounted_workbench_anchors_reflows_and_temporarily_collapses_the_same_cards() {
        for (width, expected_count, expected_width) in [(960.0, 3, 360.0), (335.0, 2, 311.0)] {
            let height = 400.0;
            let viewport = Size::new(px(width), px(height));
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let _entered = runtime.enter();
            let mut core = Core::new(ApproxTextEngine, viewport);
            core.set_task_runtime(runtime.handle().clone());
            core.set_environment(Environment {
                os: Os::Windows,
                window: viewport,
                ..Default::default()
            });
            core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
            let mut mounted = Mounted::default();
            settle(&mut core, &mut mounted);
            let shell = MOUNTED.with(|shell| shell.take().expect("real workbench"));
            let active = shell.clone();
            inspect(&mut core, move || {
                for number in 0..4 {
                    active.notifications.post(
                        "layout",
                        Severity::Error,
                        format!("Notice {number}"),
                        "Test detail",
                        None,
                    );
                }
            });
            settle(&mut core, &mut mounted);
            let stack = core
                .measure(mounted.stack.expect("mounted notification layer"))
                .unwrap()
                .frame;
            assert_eq!(stack.size.width.0, expected_width);
            assert!(
                (width - (stack.origin.x.0 + stack.size.width.0) - 12.0).abs() < 0.01,
                "{stack:?}"
            );
            assert!(
                (height - (stack.origin.y.0 + stack.size.height.0) - 38.0).abs() < 0.01,
                "{stack:?}"
            );
            assert_eq!(mounted.cards.len(), expected_count);
            let mut cards: Vec<_> = mounted
                .cards
                .iter()
                .map(|id| core.measure(*id).unwrap().frame)
                .collect();
            cards.sort_by(|left, right| left.origin.y.0.total_cmp(&right.origin.y.0));
            for pair in cards.windows(2) {
                let gap = pair[1].origin.y.0 - (pair[0].origin.y.0 + pair[0].size.height.0);
                assert!((gap - 8.0).abs() < 0.01, "{cards:?}");
            }
            assert!(mounted.overflow.is_some());
            let active = shell.clone();
            inspect(&mut core, move || {
                active.panel.set(language_picker::PANEL.into())
            });
            settle(&mut core, &mut mounted);
            assert!(mounted.cards.is_empty());
            assert!(mounted.overflow.is_none());
            let active = shell.clone();
            assert_eq!(
                inspect(&mut core, move || active.notifications.display.get().all),
                4
            );
            let active = shell.clone();
            inspect(&mut core, move || active.panel.set(String::new()));
            settle(&mut core, &mut mounted);
            assert_eq!(mounted.cards.len(), expected_count);
            let active = shell.clone();
            inspect(&mut core, move || {
                active.current().unwrap().source.set_composing(true)
            });
            settle(&mut core, &mut mounted);
            assert!(mounted.cards.is_empty());
            inspect(&mut core, move || {
                shell.current().unwrap().source.set_composing(false)
            });
            settle(&mut core, &mut mounted);
            assert_eq!(mounted.cards.len(), expected_count);
        }
    }

    #[test]
    fn mounted_window_timer_cancels_the_old_deadline_and_keeps_a_warning_until_its_action() {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let viewport = Size::new(px(960.0), px(400.0));
        let mut core = Core::new(ApproxTextEngine, viewport);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: viewport,
            ..Default::default()
        });
        core.mount_root(&Root::new::<NotificationWorkbench>(|| ()));
        let mut mounted = Mounted::default();
        settle(&mut core, &mut mounted);
        let shell = MOUNTED.with(|shell| shell.take().unwrap());
        let calls = Rc::new(Cell::new(0));
        let calls_for_action = calls.clone();
        let active = shell.clone();
        inspect(&mut core, move || {
            active.close_workspace();
            active.notifications.post(
                "action",
                Severity::Warning,
                "Warning",
                "",
                Some(Action::new("retry", move || {
                    calls_for_action.set(calls_for_action.get() + 1);
                })),
            );
        });
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 2);
        clock.advance_to(now() + Duration::from_millis(1000));
        let active = shell.clone();
        inspect(&mut core, move || {
            active
                .notifications
                .update_entry(1, |entry| entry.hovered = true)
        });
        settle(&mut core, &mut mounted);
        clock.advance_to(now() + Duration::from_secs(10));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 2);
        let active = shell.clone();
        inspect(&mut core, move || {
            active
                .notifications
                .update_entry(1, |entry| entry.hovered = false)
        });
        settle(&mut core, &mut mounted);
        clock.advance_to(now() + Duration::from_millis(3499));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 2);
        clock.advance_to(now() + Duration::from_millis(1));
        settle(&mut core, &mut mounted);
        assert_eq!(mounted.cards.len(), 1);
        inspect(&mut core, move || {
            shell.notifications.activate(2);
            shell.notifications.activate(2);
        });
        settle(&mut core, &mut mounted);
        assert_eq!(calls.get(), 1);
        assert!(mounted.cards.is_empty());
    }
}
