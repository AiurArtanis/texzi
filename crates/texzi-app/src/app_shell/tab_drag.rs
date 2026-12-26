use super::*;
use std::collections::BTreeMap;
use tab_actions::{Row, Target};

const DRAG_DISTANCE: f32 = 6.0;
const EDGE_FRACTION: f32 = 0.25;
const DETACH_DISTANCE: f32 = 36.0;
const MARKER_WIDTH: f32 = 2.5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub(super) fn down(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub(super) fn first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop {
    Reorder {
        before: Option<Row>,
        marker: Bounds<Points>,
    },
    Split {
        edge: Edge,
        area: Bounds<Points>,
    },
    Detach,
    Existing,
}

#[derive(Clone, Copy, PartialEq)]
struct Drag {
    sequence: u64,
    source: Target,
    anchor: ElementRef,
    position: Point<Points>,
    destination: Option<Drop>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Origin {
    sequence: u64,
    target: Target,
    anchor: ElementRef,
    node: nsh_core::NodeId,
}

impl Origin {
    fn capture(sequence: u64, target: Target, anchor: ElementRef) -> Option<Self> {
        Some(Self {
            sequence,
            target,
            anchor,
            node: anchor.node()?,
        })
    }

    pub(super) fn retained(self, shell: &Rc<Shell>) {
        let state = &shell.tab_drag;
        if shell.handoff_pending.get_untracked()
            || state.sequence.get() != self.sequence
            || !state.refs.borrow().contains(&(self.target, self.anchor))
            || self.anchor.node() != Some(self.node)
            || !tab_actions::exists(shell, self.target)
        {
            return;
        }
        state.returning.set(Some(self));
        let weak = Rc::downgrade(shell);
        set_timeout(std::time::Duration::from_millis(600), move || {
            if let Some(shell) = weak.upgrade()
                && shell.tab_drag.returning.get_untracked() == Some(self)
            {
                shell.tab_drag.returning.set(None);
            }
        });
    }
}

fn return_outline() -> View {
    let motion = !nsh_core::element::reduce_motion();
    let expanded = signal(motion);
    view()
        .test_id("texzi.tabs.detach-return")
        .absolute()
        .inset_0()
        .border(px(2.0))
        .border_color(|| color("iris"))
        .rounded(px(6.0))
        .when(motion, |v| {
            v.scale(move || if expanded.get() { 1.04_f32 } else { 1.0_f32 })
                .on_layout(move |_: &Bounds<Points>| {
                    if expanded.get_untracked() {
                        expanded.set(false);
                    }
                })
        })
        .app_class("motion-safe:transition-transform motion-safe:duration-[110ms]")
        .pointer_events(PointerEvents::None)
        .accessible(false)
}

struct Zones {
    tabs: Vec<(Row, Bounds<Points>)>,
    strip: Option<Bounds<Points>>,
    body: Option<Bounds<Points>>,
    vertical_tabs: bool,
}

pub(super) struct State {
    pub(super) strip: ElementRef,
    pub(super) strip_width: Signal<Points>,
    pub(super) body: ElementRef,
    refs: RefCell<Vec<(Target, ElementRef)>>,
    zones: RefCell<Option<Zones>>,
    drag: Signal<Option<Drag>>,
    returning: Signal<Option<Origin>>,
    sequence: Cell<u64>,
    pub(super) notice_serial: Cell<u64>,
    pub(super) incoming: Signal<bool>,
    hover: RefCell<tab_handoff::Hover>,
}

impl State {
    pub(super) fn local_drag(&self) -> bool {
        self.drag.get_untracked().is_some()
    }
    pub(super) fn new() -> Self {
        Self {
            strip: element_ref(),
            strip_width: signal(px(0.0)),
            body: element_ref(),
            refs: RefCell::new(Vec::new()),
            zones: RefCell::new(None),
            drag: signal(None),
            returning: signal(None),
            sequence: Cell::new(0),
            notice_serial: Cell::new(0),
            incoming: signal(false),
            hover: RefCell::default(),
        }
    }
}

fn bounds(measured: nsh_core::Measurement) -> Bounds<Points> {
    Bounds {
        origin: measured.page,
        size: measured.frame.size,
    }
}

fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds {
        origin: Point::new(px(x), px(y)),
        size: Size::new(px(width), px(height)),
    }
}

fn rect(rectangle: Bounds<Points>) -> (f32, f32, f32, f32) {
    (
        rectangle.origin.x.0,
        rectangle.origin.y.0,
        rectangle.size.width.0,
        rectangle.size.height.0,
    )
}

fn joined(a: Bounds<Points>, b: Bounds<Points>) -> Bounds<Points> {
    let (x, y, w, h) = rect(a);
    let (other_x, other_y, other_w, other_h) = rect(b);
    let left = x.min(other_x);
    let top = y.min(other_y);
    rectangle(
        left,
        top,
        (x + w).max(other_x + other_w) - left,
        (y + h).max(other_y + other_h) - top,
    )
}

fn preview_for(body: Bounds<Points>, edge: Edge) -> Bounds<Points> {
    let (x, y, width, height) = rect(body);
    let side = width * EDGE_FRACTION;
    let end = height * EDGE_FRACTION;
    match edge {
        Edge::Left => rectangle(x, y, side, height),
        Edge::Right => rectangle(x + width - side, y, side, height),
        Edge::Top => rectangle(x, y, width, end),
        Edge::Bottom => rectangle(x, y + height - end, width, end),
    }
}

fn edge_at(body: Bounds<Points>, point: Point<Points>) -> Option<Edge> {
    if !body.contains(&point) {
        return None;
    }
    let (x, y, width, height) = rect(body);
    let x_distance = width * EDGE_FRACTION;
    let y_distance = height * EDGE_FRACTION;
    [
        (Edge::Left, point.x.0 - x, x_distance),
        (Edge::Right, x + width - point.x.0, x_distance),
        (Edge::Top, point.y.0 - y, y_distance),
        (Edge::Bottom, y + height - point.y.0, y_distance),
    ]
    .into_iter()
    .filter(|(_, distance, limit)| *distance <= *limit)
    .min_by(|(_, left, _), (_, right, _)| left.total_cmp(right))
    .map(|(edge, _, _)| edge)
}

fn outside_client(window: Size<Points>, point: Point<Points>) -> bool {
    window.width.0 > 0.0
        && window.height.0 > 0.0
        && (point.x.0 <= -DETACH_DISTANCE
            || point.y.0 <= -DETACH_DISTANCE
            || point.x.0 >= window.width.0 + DETACH_DISTANCE
            || point.y.0 >= window.height.0 + DETACH_DISTANCE)
}

fn drag_started(delta: Point<Points>) -> bool {
    delta.x.0.hypot(delta.y.0) >= DRAG_DISTANCE
}

fn resolve(
    zones: &Zones,
    source: Row,
    window: Size<Points>,
    point: Point<Points>,
    split_available: bool,
) -> Option<Drop> {
    if outside_client(window, point) {
        return Some(Drop::Detach);
    }
    if let Some(strip) = zones.strip.filter(|area| area.contains(&point)) {
        let (x, y, width, height) = rect(strip);
        let present: Vec<_> = zones
            .tabs
            .iter()
            .filter(|(row, _)| *row != source)
            .collect();
        let vertical = zones.vertical_tabs;
        let hit = present.iter().find(|(_, area)| {
            if vertical {
                point.y < area.center().y
            } else {
                point.x < area.center().x
            }
        });
        let before = hit.map(|(row, _)| *row);
        let leading = |area: &Bounds<Points>| {
            if vertical {
                area.origin.y.0
            } else {
                area.origin.x.0
            }
        };
        let trailing = |area: &Bounds<Points>| {
            if vertical {
                area.origin.y.0 + area.size.height.0
            } else {
                area.origin.x.0 + area.size.width.0
            }
        };
        let boundary = hit
            .map(|(_, area)| leading(area) - 2.0)
            .or_else(|| present.last().map(|(_, area)| trailing(area) + 2.0))
            .unwrap_or_else(|| leading(&strip));
        let marker = if vertical {
            rectangle(
                x + 4.0,
                boundary.clamp(y, (y + height - MARKER_WIDTH).max(y)),
                (width - 8.0).max(0.0),
                MARKER_WIDTH,
            )
        } else {
            rectangle(
                boundary.clamp(x, (x + width - MARKER_WIDTH).max(x)),
                y + 4.0,
                MARKER_WIDTH,
                (height - 8.0).max(0.0),
            )
        };
        return Some(Drop::Reorder { before, marker });
    }
    if split_available
        && let Some(body) = zones.body
        && let Some(edge) = edge_at(body, point)
    {
        return Some(Drop::Split {
            edge,
            area: preview_for(body, edge),
        });
    }
    None
}

fn start(shell: Rc<Shell>, source: Target, anchor: ElementRef, position: Point<Points>) {
    let state = &shell.tab_drag;
    cancel(&shell);
    state.returning.set(None);
    if source == Target::Settings {
        shell.settings_view.begin_tab_drag();
    }
    let vertical_tabs = shell.is_bookshelf();
    let sequence = state.sequence.get().wrapping_add(1);
    state.sequence.set(sequence);
    state.drag.set(Some(Drag {
        sequence,
        source,
        anchor,
        position,
        destination: None,
    }));
    let strip = state.strip.measure();
    let body = state.body.measure();
    let measured: Vec<_> = state
        .refs
        .borrow()
        .iter()
        .map(|(target, anchor)| (tab_actions::visual_row(&shell, *target), anchor.measure()))
        .collect();
    spawn(async move {
        let strip = strip.await.map(bounds);
        let body = body.await.map(bounds);
        let mut union = BTreeMap::<Row, Bounds<Points>>::new();
        for (key, frame) in measured {
            let Some(frame) = frame.await.map(bounds) else {
                continue;
            };
            union
                .entry(key)
                .and_modify(|old| *old = joined(*old, frame))
                .or_insert(frame);
        }
        let mut tabs: Vec<_> = union.into_iter().collect();
        let center = |bounds: &Bounds<Points>| {
            let point = bounds.center();
            if vertical_tabs { point.y.0 } else { point.x.0 }
        };
        tabs.sort_by(|(_, a), (_, b)| center(a).total_cmp(&center(b)));
        if let Some(drag) = shell
            .tab_drag
            .drag
            .get_untracked()
            .filter(|drag| drag.sequence == sequence)
        {
            shell.tab_drag.zones.replace(Some(Zones {
                tabs,
                strip,
                body,
                vertical_tabs,
            }));
            moved(&shell, drag.position);
        }
    });
}

fn moved(shell: &Shell, position: Point<Points>) {
    let state = &shell.tab_drag;
    let Some(drag) = state.drag.get_untracked() else {
        return;
    };
    let window = nsh_core::element::window();
    let outside = position.x.0 < 0.
        || position.y.0 < 0.
        || position.x.0 >= window.width.0
        || position.y.0 >= window.height.0;
    if !outside {
        state.hover.borrow_mut().clear();
    }
    let destination =
        if tab_actions::interactions_blocked(shell) || !tab_actions::exists(shell, drag.source) {
            None
        } else if !cfg!(test)
            && outside
            && state
                .hover
                .borrow_mut()
                .update(drag.source == Target::Settings)
        {
            Some(Drop::Existing)
        } else if outside_client(window, position) {
            Some(Drop::Detach)
        } else {
            state.zones.borrow().as_ref().and_then(|zones| {
                resolve(
                    zones,
                    tab_actions::visual_row(shell, drag.source),
                    window,
                    position,
                    tab_actions::split_available(shell, drag.source),
                )
            })
        };
    state.drag.set(Some(Drag {
        position,
        destination,
        ..drag
    }));
}

pub(super) fn cancel(shell: &Shell) -> bool {
    let active = shell.tab_drag.drag.get_untracked().is_some();
    if active {
        shell.tab_drag.drag.set(None);
    }
    shell.tab_drag.hover.borrow_mut().clear();
    shell.tab_drag.zones.replace(None);
    active
}

fn release(shell: &Rc<Shell>, position: Point<Points>) {
    let previous = shell
        .tab_drag
        .drag
        .get_untracked()
        .and_then(|d| d.destination);
    moved(shell, position);
    let drag = shell.tab_drag.drag.get_untracked();
    let peer = shell.tab_drag.hover.borrow_mut().release();
    cancel(shell);
    let Some(drag) = drag else { return };
    if !tab_actions::exists(shell, drag.source) {
        return;
    }
    match drag.destination {
        Some(Drop::Reorder { before, .. }) => tab_actions::move_before(shell, drag.source, before),
        Some(Drop::Split { edge, .. }) => shell.request_tab_split(drag.source, edge),
        Some(Drop::Existing) => {
            let origin = Origin::capture(drag.sequence, drag.source, drag.anchor);
            if let Some(peer) = peer {
                tab_handoff::send_to(shell, drag.source, origin, Some(peer));
            } else {
                if let Some(origin) = origin {
                    origin.retained(shell);
                }
                shell
                    .notice
                    .set(crate::i18n::text("transfer.unavailable").to_owned());
            }
        }
        Some(Drop::Detach) if previous == Some(Drop::Existing) => {}
        Some(Drop::Detach) => tab_handoff::send(
            shell,
            drag.source,
            Origin::capture(drag.sequence, drag.source, drag.anchor),
        ),
        None => {}
    }
}

pub(super) fn reveal_when_active(
    shell: &Shell,
    here: ElementRef,
    active: impl Fn() -> bool + 'static,
) {
    let selected = computed(active);
    let strip_width = shell.tab_drag.strip_width;
    // Resolve against the layout of this commit, including the new tab and
    // any controls that were added to the strip. Never track user scrolling.
    effect(move || {
        if selected.get() {
            // Caption buttons and sidebars can settle after startup activation.
            strip_width.get();
            nsh_core::element::after_render(move || {
                if selected.try_get() == Some(true) {
                    here.reveal(nsh_core::RevealOptions::default().animated(false));
                }
            });
        }
    });
}

pub(super) fn decorate(shell: Rc<Shell>, target: Target, trigger: View) -> View {
    let here = element_ref();
    shell.tab_drag.refs.borrow_mut().push((target, here));
    let tabs = shell.clone();
    reveal_when_active(&shell, here, move || {
        tabs.results.active.get().is_none()
            && !tabs.is_bookshelf()
            && match target {
                Target::Settings => tabs.settings_active(),
                Target::Document(id) => {
                    !tabs.settings_active() && !tabs.second_active.get() && tabs.active.get() == id
                }
                Target::Secondary(id) => {
                    !tabs.settings_active()
                        && tabs.second_active.get()
                        && tabs.visible_split().is_some_and(|doc| doc.id == id)
                }
            }
    });
    let dead = shell.clone();
    cleanup(move || {
        dead.tab_drag
            .refs
            .borrow_mut()
            .retain(|(_, anchor)| *anchor != here);
        if dead
            .tab_drag
            .returning
            .get_untracked()
            .is_some_and(|origin| origin.anchor == here)
        {
            dead.tab_drag.returning.set(None);
        }
        if dead
            .tab_drag
            .drag
            .get_untracked()
            .is_some_and(|drag| drag.anchor == here)
        {
            cancel(&dead);
        }
    });
    let returning = shell.tab_drag.returning;
    let ask = shell.clone();
    let begin = shell.clone();
    let next = shell.clone();
    let stop = shell.clone();
    let paint = shell.clone();
    let shift = computed(move || {
        let Some(drag) = paint.tab_drag.drag.get() else {
            return (0.0, 0.0);
        };
        let row = tab_actions::visual_row(&paint, target);
        if row == tab_actions::visual_row(&paint, drag.source)
            || !matches!(drag.destination, Some(Drop::Reorder { before: Some(before), .. }) if before == row)
        {
            return (0.0, 0.0);
        }
        if paint.is_bookshelf() {
            (0.0, 6.0)
        } else {
            (6.0, 0.0)
        }
    });
    trigger
        .element_ref(&here)
        .child(when(
            move || {
                returning
                    .get()
                    .is_some_and(|origin| origin.target == target && origin.anchor == here)
            },
            return_outline,
        ))
        .translate_x(move || DefiniteLength::from(px(shift.get().0)))
        .translate_y(move || DefiniteLength::from(px(shift.get().1)))
        .app_class("motion-safe:transition-transform motion-safe:duration-[110ms]")
        .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
            if tab_actions::interactions_blocked(&ask) || !tab_actions::exists(&ask, target) {
                return;
            }
            if drag_started(request.event.gesture.delta) {
                request.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |event: &ResponderEvent| {
            start(begin.clone(), target, here, event.page)
        })
        .on_responder_move(move |event: &ResponderEvent| moved(&next, event.page))
        .on_responder_release(move |event: &ResponderEvent| release(&stop, event.page))
        .on_responder_terminate(move |_: &ResponderEvent| {
            cancel(&shell);
        })
}

pub(super) fn preview(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        if shell.tab_drag.incoming.get() {
            return Some(
                view()
                    .test_id("texzi.tabs.drop-existing")
                    .absolute()
                    .inset(px(4.0))
                    .z_index(16)
                    .pointer_events(PointerEvents::None)
                    .border(px(2.5))
                    .border_color(|| color("iris"))
                    .items_center()
                    .child(
                        text(crate::i18n::text("transfer.appendHere"))
                            .bg(|| color("paper"))
                            .p(px(10.0)),
                    )
                    .into_element(),
            );
        }
        let drag = shell.tab_drag.drag.get()?;
        let (area, split) = match drag.destination? {
            Drop::Reorder { marker, .. } => (marker, false),
            Drop::Split { area, .. } => (area, true),
            Drop::Existing => return None,
            Drop::Detach => return Some(detach_preview(&shell, drag).into_element()),
        };
        Some(
            view()
                .test_id(if split {
                    "texzi.tabs.drop-split"
                } else {
                    "texzi.tabs.drop-order"
                })
                .absolute()
                .left(area.origin.x)
                .top(area.origin.y)
                .w(area.size.width)
                .h(area.size.height)
                .z_index(15)
                .pointer_events(PointerEvents::None)
                .accessible(false)
                .bg(move || current_color("iris").alpha(if split { 0.18 } else { 1.0 }))
                .when(split, |view| {
                    view.rounded(px(8.0))
                        .border(px(2.0))
                        .border_color(|| color("iris"))
                })
                .child((!split).then(|| indicator_caps(area)))
                .into_element(),
        )
    })
}

fn indicator_caps(area: Bounds<Points>) -> impl IntoElement {
    let vertical = area.size.height >= area.size.width;
    view()
        .absolute()
        .inset_0()
        .children([false, true].map(|end| {
            view()
                .absolute()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(|| color("iris"))
                .when(vertical, |v| v.left(px((MARKER_WIDTH - 6.0) * 0.5)))
                .when(!vertical, |v| v.top(px((MARKER_WIDTH - 6.0) * 0.5)))
                .when(vertical && end, |v| v.bottom(px(-2.0)))
                .when(vertical && !end, |v| v.top(px(-2.0)))
                .when(!vertical && end, |v| v.right(px(-2.0)))
                .when(!vertical && !end, |v| v.left(px(-2.0)))
        }))
}

fn detach_preview(shell: &Shell, drag: Drag) -> impl IntoElement {
    const WIDTH: f32 = 214.0;
    const HEIGHT: f32 = 112.0;
    let window = nsh_core::element::window();
    let name = match drag.source {
        Target::Settings => crate::i18n::text("common.settings").into(),
        Target::Document(id) => shell.docs.with(|docs| {
            docs.iter()
                .find(|doc| doc.id == id)
                .map_or_else(String::new, |doc| doc.name())
        }),
        Target::Secondary(id) => shell
            .split
            .get()
            .filter(|doc| doc.id == id)
            .map_or_else(String::new, |doc| doc.name()),
    };
    let left =
        (drag.position.x.0 - WIDTH * 0.5).clamp(8.0, (window.width.0 - WIDTH - 8.0).max(8.0));
    let top = (drag.position.y.0 - 16.0).clamp(8.0, (window.height.0 - HEIGHT - 8.0).max(8.0));
    view()
        .test_id("texzi.tabs.detach-preview")
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .z_index(15)
        .p(px(12.0))
        .gap(px(5.0))
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .rounded(px(10.0))
        .border(px(1.5))
        .border_color(|| color("iris"))
        .bg(|| color("paper"))
        .child(
            text(crate::i18n::text("tab.moveToANewTexziWindow")).font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            text(name)
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail),
        )
        .child(
            text(crate::i18n::text("tab.releaseToMoveEscToToCancel"))
                .text_size(px(font_size("meta")))
                .text_color(secondary_foreground),
        )
}

#[cfg(test)]
pub(super) fn mounted_anchor(shell: &Shell, target: Target) -> ElementRef {
    shell
        .tab_drag
        .refs
        .borrow()
        .iter()
        .find(|(t, a)| *t == target && a.node().is_some())
        .unwrap()
        .1
}

#[cfg(test)]
pub(super) fn dragging(shell: &Shell) -> Option<Target> {
    shell.tab_drag.drag.get_untracked().map(|drag| drag.source)
}

#[cfg(test)]
pub(super) fn detach_mounted(shell: &Rc<Shell>, target: Target) {
    let anchor = mounted_anchor(shell, target);
    start(shell.clone(), target, anchor, point(px(30.0), px(12.0)));
    release(shell, point(px(-80.0), px(12.0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static DRAG_SOURCE: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    }

    thread_local! {
        static SHELF: Cell<bool> = const {Cell::new(false)};
    }
    #[component]
    fn ReturnFixture() -> impl IntoElement {
        let shell = Shell::new();
        let shelf = SHELF.get();
        shell.settings.apply(
            settings::WORKBENCH_LAYOUT,
            None,
            Some(if shelf { "bookshelf" } else { "modern" }.into()),
        );
        shell.settings_tab.set(SettingsTab::Inactive);
        DRAG_SOURCE.set(Some(shell.clone()));
        view()
            .size_full()
            .when(!shelf, |v| v.flex_row())
            .child(workbench_tabs(shell, shelf))
    }

    #[test]
    fn only_the_live_source_tab_gets_a_motion_safe_return_outline() {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Core, MountItem, TransformKind,
            element::{Environment, Root},
        };
        for shelf in [false, true] {
            for reduced in [false, true] {
                SHELF.set(shelf);
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .unwrap();
                let _guard = runtime.enter();
                let window = size(px(900.), px(640.));
                let mut core = Core::new(ApproxTextEngine, window);
                core.set_environment(Environment {
                    window,
                    os: nsh_core::platform::Os::Windows,
                    reduce_motion: reduced,
                    ..Default::default()
                });
                core.set_class_environment(nsh_core::tailwind::ClassEnvironment {
                    reduce_motion: reduced,
                    ..Default::default()
                });
                core.set_task_runtime(runtime.handle().clone());
                core.mount_root(
                    &Root::new::<ReturnFixture>(|| ()).tokens(crate::origami::initial_tokens()),
                );
                settle_layout(&mut core, |_| {});
                let shell = DRAG_SOURCE.take().unwrap();
                let capture = |shell: &Rc<Shell>, target| {
                    let anchor = shell
                        .tab_drag
                        .refs
                        .borrow()
                        .iter()
                        .find(|(t, a)| *t == target && a.node().is_some())
                        .unwrap()
                        .1;
                    Origin::capture(shell.tab_drag.sequence.get(), target, anchor).unwrap()
                };
                let (doc, settings) = inspect(&mut core, {
                    let shell = shell.clone();
                    move || {
                        let doc = capture(&shell, Target::Document(shell.primary().unwrap().id));
                        let settings = capture(&shell, Target::Settings);
                        shell.handoff_pending.set(true);
                        doc.retained(&shell);
                        assert!(shell.tab_drag.returning.get().is_none());
                        shell.handoff_pending.set(false);
                        (doc, settings)
                    }
                });
                let target = if shelf { settings } else { doc };
                let before = core.measure(target.node).unwrap().frame;
                inspect(&mut core, {
                    let shell = shell.clone();
                    move || target.retained(&shell)
                });
                let mut parents = BTreeMap::new();
                let mut styles = Vec::new();
                let mut rings = Vec::new();
                settle_layout(&mut core, |item| match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::ViewProps { id, props }
                        if props.test_id.as_deref() == Some("texzi.tabs.detach-return") =>
                    {
                        rings.push(id)
                    }
                    MountItem::ViewStyle { id, style } => styles.push((id, style)),
                    MountItem::Command {
                        command: nsh_core::Command::Focus,
                        ..
                    } => panic!("return feedback moved focus"),
                    _ => {}
                });
                rings.dedup();
                assert_eq!(rings.len(), 1);
                let ring = rings[0];
                assert_eq!(parents[&ring], target.node);
                assert_eq!(core.measure(target.node).unwrap().frame, before);
                let frames: Vec<_> = styles
                    .iter()
                    .filter(|(id, _)| *id == ring)
                    .map(|(_, s)| s)
                    .collect();
                assert!(!frames.is_empty());
                let scale = |s: &nsh_core::ViewStyle| {
                    s.transform
                        .ops()
                        .iter()
                        .find(|op| op.kind == TransformKind::Scale)
                        .map_or(1., |op| op.value)
                };
                assert_eq!(scale(frames.last().unwrap()), 1.);
                if reduced {
                    assert!(
                        frames
                            .iter()
                            .all(|s| scale(s) == 1. && s.transition.is_none())
                    );
                } else {
                    assert!(
                        frames
                            .iter()
                            .any(|s| scale(s) > 1. && s.transition.is_some())
                    );
                }
                inspect(&mut core, move || {
                    start(
                        shell.clone(),
                        doc.target,
                        doc.anchor,
                        point(px(10.), px(10.)),
                    );
                    cancel(&shell);
                    target.retained(&shell);
                    assert!(shell.tab_drag.returning.get().is_none());
                    let closing = capture(&shell, Target::Settings);
                    shell.settings_tab.set(SettingsTab::Closed);
                    closing.retained(&shell);
                    assert!(shell.tab_drag.returning.get().is_none());
                });
                settle_layout(&mut core, |_| {});
                assert!(core.measure(ring).is_none());
            }
        }
    }

    #[component]
    fn PreviewFixture() -> impl IntoElement {
        let shell = Shell::new();
        shell.settings_tab.set(SettingsTab::Active);
        shell.tab_drag.drag.set(Some(Drag {
            sequence: 1,
            source: Target::Settings,
            anchor: shell.tab_drag.strip,
            position: point(px(636.0), px(155.0)),
            destination: Some(Drop::Detach),
        }));
        DRAG_SOURCE.set(Some(shell.clone()));
        view().size_full().child(preview(shell))
    }

    #[test]
    fn the_mounted_detach_preview_fits_the_client_and_escape_keeps_the_settings_tab() {
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{
            ApproxTextEngine, Core, MountItem,
            element::{Environment, Root},
        };
        let window = size(px(600.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            window,
            os: nsh_core::platform::Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<PreviewFixture>(|| ()));
        let mut ghost = None;
        let mut has_title = false;
        settle_layout(&mut core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("texzi.tabs.detach-preview") =>
            {
                ghost = Some(id)
            }
            MountItem::Text { text, .. } if text.visible_text() == "设置" => has_title = true,
            _ => {}
        });
        let ghost = ghost.unwrap();
        let frame = core.measure(ghost).unwrap();
        assert_eq!(frame.frame.size, size(px(214.0), px(112.0)));
        assert!(frame.page.x.0 >= 0.0 && frame.page.x.0 + frame.frame.size.width.0 <= 600.0);
        assert!(has_title);
        let shell = DRAG_SOURCE.with(|source| source.take().unwrap());
        inspect(&mut core, move || {
            shell.handle_escape();
            release(&shell, point(px(636.0), px(155.0)));
            assert!(shell.settings_active());
            assert!(!shell.handoff_pending.get());
        });
        settle_layout(&mut core, |_| {});
        assert!(core.measure(ghost).is_none());
    }

    #[test]
    fn only_the_edge_previews_split_and_outside_client_detaches() {
        let body = rectangle(44.0, 88.0, 550.0, 300.0);
        let zones = Zones {
            tabs: vec![],
            strip: None,
            body: Some(body),
            vertical_tabs: false,
        };
        let window = Size::new(px(600.0), px(420.0));
        let source = Row::Document(1);
        for (position, edge) in [
            ((181.5, 225.0), Edge::Left),
            ((456.5, 225.0), Edge::Right),
            ((320.0, 163.0), Edge::Top),
            ((320.0, 313.0), Edge::Bottom),
        ] {
            let at = Point::new(px(position.0), px(position.1));
            assert_eq!(
                resolve(&zones, source, window, at, true),
                Some(Drop::Split {
                    edge,
                    area: preview_for(body, edge)
                })
            );
            assert_eq!(resolve(&zones, source, window, at, false), None);
        }
        assert_eq!(
            resolve(
                &zones,
                source,
                window,
                Point::new(px(250.0), px(230.0)),
                true
            ),
            None
        );
        assert_eq!(
            resolve(
                &zones,
                source,
                window,
                Point::new(px(-36.0), px(100.0)),
                true
            ),
            Some(Drop::Detach)
        );
        assert_eq!(
            resolve(
                &zones,
                source,
                window,
                Point::new(px(-35.99), px(100.0)),
                true
            ),
            None
        );
        assert!(!drag_started(point(px(5.99), px(0.0))));
        assert!(drag_started(point(px(6.0), px(0.0))));
        assert_eq!(
            preview_for(body, Edge::Right),
            rectangle(456.5, 88.0, 137.5, 300.0)
        );
        assert_eq!(
            preview_for(body, Edge::Bottom),
            rectangle(44.0, 313.0, 550.0, 75.0)
        );
    }

    #[test]
    fn bookshelf_uses_vertical_rows_and_a_horizontal_slot_indicator() {
        let strip = rectangle(44.0, 88.0, 196.0, 220.0);
        let a = Row::Document(1);
        let b = Row::Document(2);
        let zones = Zones {
            tabs: vec![
                (a, rectangle(48.0, 92.0, 188.0, 34.0)),
                (b, rectangle(48.0, 130.0, 188.0, 34.0)),
            ],
            strip: Some(strip),
            body: None,
            vertical_tabs: true,
        };
        let window = Size::new(px(600.0), px(420.0));
        assert_eq!(
            resolve(&zones, a, window, Point::new(px(120.0), px(141.0)), false),
            Some(Drop::Reorder {
                before: Some(b),
                marker: rectangle(48.0, 128.0, 188.0, 2.5)
            }),
        );
        assert_eq!(
            resolve(&zones, a, window, Point::new(px(120.0), px(170.0)), false),
            Some(Drop::Reorder {
                before: None,
                marker: rectangle(48.0, 166.0, 188.0, 2.5)
            }),
        );
    }
}
