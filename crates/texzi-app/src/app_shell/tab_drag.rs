use super::*;
use std::collections::BTreeMap;
use tab_actions::{Row, Target};

const DRAG_DISTANCE: f32 = 5.0;
const EDGE_DISTANCE: f32 = 62.0;
const DETACH_DISTANCE: f32 = 16.0;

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
}

#[derive(Clone, Copy, PartialEq)]
struct Drag {
    sequence: u64,
    source: Target,
    anchor: ElementRef,
    position: Point<Points>,
    destination: Option<Drop>,
}

struct Zones {
    tabs: Vec<(Row, Bounds<Points>)>,
    strip: Option<Bounds<Points>>,
    body: Option<Bounds<Points>>,
    vertical_tabs: bool,
}

pub(super) struct State {
    pub(super) strip: ElementRef,
    pub(super) body: ElementRef,
    refs: RefCell<Vec<(Target, ElementRef)>>,
    zones: RefCell<Option<Zones>>,
    drag: Signal<Option<Drag>>,
    sequence: Cell<u64>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            strip: element_ref(),
            body: element_ref(),
            refs: RefCell::new(Vec::new()),
            zones: RefCell::new(None),
            drag: signal(None),
            sequence: Cell::new(0),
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
    match edge {
        Edge::Left => rectangle(x, y, width * 0.5, height),
        Edge::Right => rectangle(x + width * 0.5, y, width * 0.5, height),
        Edge::Top => rectangle(x, y, width, height * 0.5),
        Edge::Bottom => rectangle(x, y + height * 0.5, width, height * 0.5),
    }
}

fn edge_at(body: Bounds<Points>, point: Point<Points>) -> Option<Edge> {
    if !body.contains(&point) {
        return None;
    }
    let (x, y, width, height) = rect(body);
    let x_distance = (width * 0.22).min(EDGE_DISTANCE);
    let y_distance = (height * 0.22).min(EDGE_DISTANCE);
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

fn resolve(
    zones: &Zones,
    source: Row,
    window: Size<Points>,
    point: Point<Points>,
    split_available: bool,
) -> Option<Drop> {
    let outside = point.x.0 < -DETACH_DISTANCE
        || point.y.0 < -DETACH_DISTANCE
        || point.x.0 > window.width.0 + DETACH_DISTANCE
        || point.y.0 > window.height.0 + DETACH_DISTANCE;
    if outside {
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
                boundary.clamp(y, (y + height - 2.0).max(y)),
                (width - 8.0).max(0.0),
                2.0,
            )
        } else {
            rectangle(
                boundary.clamp(x, (x + width - 2.0).max(x)),
                y + 4.0,
                2.0,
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
    let destination = state.zones.borrow().as_ref().and_then(|zones| {
        (!tab_actions::interactions_blocked(shell) && tab_actions::exists(shell, drag.source))
            .then(|| {
                resolve(
                    zones,
                    tab_actions::visual_row(shell, drag.source),
                    nsh_core::element::window(),
                    position,
                    tab_actions::split_available(shell, drag.source),
                )
            })
            .flatten()
    });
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
    shell.tab_drag.zones.replace(None);
    active
}

fn release(shell: &Rc<Shell>, position: Point<Points>) {
    moved(shell, position);
    let drag = shell.tab_drag.drag.get_untracked();
    cancel(shell);
    let Some(drag) = drag else { return };
    if !tab_actions::exists(shell, drag.source) {
        return;
    }
    match drag.destination {
        Some(Drop::Reorder { before, .. }) => tab_actions::move_before(shell, drag.source, before),
        Some(Drop::Split { edge, .. }) => shell.request_tab_split(drag.source, edge),
        Some(Drop::Detach) => shell.request_tab_detach(drag.source),
        None => {}
    }
}

pub(super) fn decorate(shell: Rc<Shell>, target: Target, trigger: View) -> View {
    let here = element_ref();
    shell.tab_drag.refs.borrow_mut().push((target, here));
    let dead = shell.clone();
    cleanup(move || {
        dead.tab_drag
            .refs
            .borrow_mut()
            .retain(|(_, anchor)| *anchor != here);
        if dead
            .tab_drag
            .drag
            .get_untracked()
            .is_some_and(|drag| drag.anchor == here)
        {
            cancel(&dead);
        }
    });
    let ask = shell.clone();
    let begin = shell.clone();
    let next = shell.clone();
    let stop = shell.clone();
    trigger
        .element_ref(&here)
        .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
            if tab_actions::interactions_blocked(&ask) || !tab_actions::exists(&ask, target) {
                return;
            }
            let delta = request.event.gesture.delta;
            if delta.x.0.hypot(delta.y.0) >= DRAG_DISTANCE {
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
        let drag = shell.tab_drag.drag.get()?;
        let (area, split) = match drag.destination? {
            Drop::Reorder { marker, .. } => (marker, false),
            Drop::Split { area, .. } => (area, true),
            Drop::Detach => return None,
        };
        Some(
            view()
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
                }),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
            ((46.0, 225.0), Edge::Left),
            ((590.0, 225.0), Edge::Right),
            ((320.0, 90.0), Edge::Top),
            ((320.0, 384.0), Edge::Bottom),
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
                Point::new(px(-18.0), px(100.0)),
                true
            ),
            Some(Drop::Detach)
        );
        assert_eq!(
            resolve(
                &zones,
                source,
                window,
                Point::new(px(-2.0), px(100.0)),
                true
            ),
            None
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
                marker: rectangle(48.0, 128.0, 188.0, 2.0)
            }),
        );
        assert_eq!(
            resolve(&zones, a, window, Point::new(px(120.0), px(170.0)), false),
            Some(Drop::Reorder {
                before: None,
                marker: rectangle(48.0, 166.0, 188.0, 2.0)
            }),
        );
    }
}
