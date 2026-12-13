//! Tagged native scrolling for a heading picked from Texzi's outline.
use std::rc::Rc;

use nsh_core::{
    Command, EventKind, EventPayload, Point, Points, ViewKind,
    scroll::{self as shared, ScrollHost},
};
use serde_json::{Value, json};

use super::{Host, rich_thumb};
use crate::{surface::Surface, view::NshView};

const MAX_WIRE_INTEGER: u64 = (1 << 53) - 1;
pub(crate) const NAME: &str = "texziOutlineScroll";
const SETTLED: &str = "texziOutlineScrollSettled";
const CANCELLED: &str = "texziOutlineScrollCancelled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    id: u64,
    leg: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Active {
    ticket: Ticket,
    moving: bool,
}

#[derive(Default)]
pub(crate) struct State {
    newest: u64,
    active: Option<Active>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    Move {
        start: bool,
        ticket: Ticket,
        y: f32,
        animated: bool,
    },
    Cancel(u64),
}

fn wire_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|id| *id > 0 && *id <= MAX_WIRE_INTEGER)
}

fn parse(args: &Value) -> Option<Operation> {
    match args.as_array()?.as_slice() {
        [op, id] if op.as_str() == Some("cancel") => Some(Operation::Cancel(wire_id(id)?)),
        [op, id, leg, y, animated] => {
            let start = match op.as_str()? {
                "start" => true,
                "retarget" => false,
                _ => return None,
            };
            let leg = leg.as_u64().filter(|leg| *leg <= MAX_WIRE_INTEGER)?;
            if start != (leg == 0) {
                return None;
            }
            let y = y.as_f64()? as f32;
            if !y.is_finite() {
                return None;
            }
            Some(Operation::Move {
                start,
                ticket: Ticket {
                    id: wire_id(id)?,
                    leg,
                },
                y,
                animated: animated.as_bool()?,
            })
        }
        _ => None,
    }
}

impl State {
    fn accept(&mut self, start: bool, ticket: Ticket) -> Option<Option<Active>> {
        if start {
            if ticket.id <= self.newest {
                return None;
            }
            self.newest = ticket.id;
        } else if !self.active.is_some_and(|old| {
            old.ticket.id == ticket.id && old.ticket.leg.checked_add(1) == Some(ticket.leg)
        }) {
            return None;
        }
        let old = self.active.replace(Active {
            ticket,
            moving: true,
        });
        Some(old.filter(|_| start))
    }

    fn cancel(&mut self, id: Option<u64>) -> Option<Active> {
        if let Some(id) = id {
            self.newest = self.newest.max(id);
        }
        self.active
            .filter(|current| id.is_none_or(|id| id == current.ticket.id))?;
        self.active.take()
    }

    fn settle(&mut self) -> Option<Ticket> {
        let current = self.active.as_mut().filter(|current| current.moving)?;
        current.moving = false;
        Some(current.ticket)
    }
}

fn is_rich_view(view: &NshView) -> bool {
    let state = view.state();
    state.kind == ViewKind::Scroll
        && matches!(
            state.props.test_id.as_deref(),
            Some("rich-editor-document-scroll" | "rich-editor-document-scroll.secondary")
        )
}

fn mounted(view: &NshView) -> bool {
    if !view.attached() {
        return false;
    }
    let mut at = Some(view.clone());
    while let Some(item) = at {
        if item.state().live.as_ref().is_some_and(|live| live.dying()) {
            return false;
        }
        at = item.parent_view();
    }
    true
}

fn reported(view: &NshView) -> Option<Point<Points>> {
    let state = view.state();
    state
        .scroll
        .as_ref()
        .map(|scroll| scroll.reported(state.frame.size))
}

fn destination(view: &NshView, y: f32) -> Option<Point<Points>> {
    let state = view.state();
    let scroll = state.scroll.as_ref()?;
    let size = state.frame.size;
    if scroll.horizontal
        || !scroll.behavior.enabled
        || !(size.height.0.is_finite() && size.height.0 > 0.0)
    {
        return None;
    }
    let offset = scroll.reported(size);
    let top = -scroll.behavior.content_inset.top.0;
    let bottom = scroll.max(size).y.0 + top;
    if !(offset.x.0.is_finite() && top.is_finite() && bottom.is_finite() && bottom >= top) {
        return None;
    }
    Some(Point::new(offset.x, Points(y.clamp(top, bottom))))
}

/// The animation can still sample its old destination after the content or
/// viewport changes. Keep the offset used to draw this leg within the live
/// range without restarting the animation or changing Core's command count.
pub(crate) fn clamp_moving(view: &NshView) -> bool {
    let mut state = view.state_mut();
    if !state
        .outline_scroll
        .as_ref()
        .and_then(|outline| outline.active)
        .is_some_and(|active| active.moving)
    {
        return false;
    }
    let size = state.frame.size;
    let Some(scroll) = state.scroll.as_mut() else {
        return false;
    };
    let max = scroll.max(size).y.0;
    let y = scroll.y.0;
    if !max.is_finite() || !y.is_finite() {
        return false;
    }
    let bounded = y.clamp(0.0, max);
    if bounded == y {
        return false;
    }
    scroll.y = Points(bounded);
    true
}

fn event(surface: &Surface, view: &NshView, name: &str, ticket: Ticket) {
    if is_rich_view(view)
        && mounted(view)
        && let Some(offset) = reported(view).filter(|offset| offset.y.0.is_finite())
    {
        surface.event(
            view.id(),
            EventKind::NativeEvent,
            EventPayload::Native {
                name: name.into(),
                data: json!([ticket.id, ticket.leg, offset.y.0]),
            },
        );
    }
}

fn private_scroll(surface: &Rc<Surface>, view: &NshView, to: Point<Points>, animated: bool) {
    let host = Host::new(surface, view);
    // Core never issued a ScrollTo for this private command. Compensate before
    // shared::command can synchronously report its normal one-step increment.
    if host
        .scroll_mut(|s, _| s.applied = s.applied.wrapping_sub(1))
        .is_some()
    {
        shared::command(
            &host,
            &Command::ScrollTo {
                x: to.x,
                y: to.y,
                animated,
            },
        );
    }
}

pub(crate) fn command(surface: &Rc<Surface>, view: &NshView, args: &Value) {
    if !is_rich_view(view) || !mounted(view) {
        return;
    }
    match parse(args) {
        Some(Operation::Move {
            start,
            ticket,
            y,
            animated,
        }) => {
            let Some(to) = destination(view, y) else {
                return;
            };
            let accepted = view
                .state_mut()
                .outline_scroll
                .get_or_insert_with(Default::default)
                .accept(start, ticket);
            let Some(old) = accepted else { return };
            if let Some(old) = old {
                event(surface, view, CANCELLED, old.ticket);
            }
            rich_thumb::supersede_view(surface, view);
            let animated = animated && !surface.environment.get().reduce_motion;
            private_scroll(surface, view, to, animated);
            if !animated {
                settled(surface, view);
            }
        }
        Some(Operation::Cancel(id)) => {
            view.state_mut()
                .outline_scroll
                .get_or_insert_with(Default::default);
            cancel(surface, view, Some(id), true);
        }
        None => {}
    }
}

/// Native ScrollEnd is emitted synchronously with the scroll state's last move.
/// Only the still-owned leg can publish a receipt.
pub(super) fn settled(surface: &Surface, view: &NshView) {
    if clamp_moving(view) {
        view.moved();
    }
    let ticket = view
        .state_mut()
        .outline_scroll
        .as_mut()
        .and_then(|state| state.settle());
    if let Some(ticket) = ticket {
        event(surface, view, SETTLED, ticket);
    }
}

fn cancel(surface: &Rc<Surface>, view: &NshView, id: Option<u64>, notify: bool) {
    let active = view
        .state_mut()
        .outline_scroll
        .as_mut()
        .and_then(|state| state.cancel(id));
    let Some(active) = active else { return };
    if active.moving
        && let Some(actual) = reported(view)
        && actual.x.0.is_finite()
        && actual.y.0.is_finite()
    {
        // A mouse notch retargets ScrollState::goal. Stop at the displayed
        // offset first so an interrupted outline target cannot pull the wheel.
        private_scroll(surface, view, actual, false);
    }
    if notify {
        event(surface, view, CANCELLED, active.ticket);
    }
}

pub(super) fn supersede(surface: &Rc<Surface>, view: &NshView) {
    cancel(surface, view, None, true);
}

pub(super) fn owns(view: &NshView) -> bool {
    view.state()
        .outline_scroll
        .as_ref()
        .is_some_and(|s| s.active.is_some())
}

/// Pointer and wheel input in the prose viewport can take over from the
/// outline even if a child view receives the gesture.
pub(crate) fn supersede_ancestor(surface: &Rc<Surface>, view: &NshView) {
    let mut at = Some(view.clone());
    while let Some(item) = at {
        if owns(&item) {
            supersede(surface, &item);
            return;
        }
        at = item.parent_view();
    }
}

/// A retained native view may be removed and reinserted between frame ticks.
/// Drop its request now, retaining the high-water generation for stale commands.
pub(crate) fn removing(surface: &Rc<Surface>, view: &NshView) {
    cancel(surface, view, None, false);
    let children = view.with_children(|children| children.to_vec());
    for child in children {
        removing(surface, &child);
    }
}

pub(super) fn detached(view: &NshView) {
    if let Some(state) = &mut view.state_mut().outline_scroll {
        state.cancel(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{Bounds, MountItem, NodeId, ROOT_ID, Size};

    fn viewport(surface: &Rc<Surface>, id: NodeId, tag: &str) -> NshView {
        let mut mount = surface.mounter.borrow_mut();
        mount.apply(
            surface,
            &MountItem::Create {
                id,
                kind: ViewKind::Scroll,
            },
        );
        mount.apply(
            surface,
            &MountItem::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            },
        );
        drop(mount);
        let view = surface.view(id).unwrap();
        {
            let mut state = view.state_mut();
            state.props.test_id = Some(tag.into());
            state.frame = Bounds::new(Point::default(), Size::new(Points(300.0), Points(400.0)));
            let scroll = state.scroll.as_mut().unwrap();
            scroll.behavior.enabled = true;
            scroll.content = Size::new(Points(300.0), Points(2000.0));
        }
        assert!(view.attached());
        view
    }

    fn advance(surface: &Rc<Surface>, view: &NshView, origin: f64, elapsed_ms: f64) {
        shared::frame(&Host::new(surface, view), origin + elapsed_ms);
    }

    fn y(view: &NshView) -> f32 {
        reported(view).unwrap().y.0
    }

    fn applied(view: &NshView) -> u32 {
        view.state().scroll.as_ref().unwrap().applied
    }

    fn events(surface: &Surface) -> Vec<(NodeId, String, Value)> {
        surface
            .take_events()
            .into_iter()
            .filter_map(|(id, kind, payload)| match (kind, payload) {
                (EventKind::NativeEvent, EventPayload::Native { name, data })
                    if matches!(name.as_ref(), SETTLED | CANCELLED) =>
                {
                    Some((id, name.to_string(), data))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reject_invalid_outline_requests_and_hold_cancelled_generation() {
        for invalid in [
            json!(["start", 0, 0, 120, true]),
            json!(["start", MAX_WIRE_INTEGER + 1, 0, 120, true]),
            json!(["start", 5, 1, 120, true]),
            json!(["start", 5, 0, 1e50, true]),
            json!(["retarget", 5, 0, 120, true]),
            json!(["retarget", 5, 1, 120, 1]),
            json!(["cancel", 5, 0]),
        ] {
            assert_eq!(parse(&invalid), None);
        }
        let mut state = State::default();
        let first = Ticket { id: 7, leg: 0 };
        assert_eq!(state.cancel(Some(7)), None);
        assert_eq!(state.accept(true, first), None, "cancel before start");
        let next = Ticket { id: 8, leg: 0 };
        assert_eq!(state.accept(true, next), Some(None));
        assert_eq!(state.settle(), Some(next));
        assert_eq!(state.settle(), None);
        assert_eq!(state.cancel(Some(7)), None);
        assert_eq!(state.accept(false, Ticket { id: 8, leg: 2 }), None);
        assert_eq!(state.accept(false, Ticket { id: 8, leg: 1 }), Some(None));
        assert!(state.cancel(None).is_some());
        assert_eq!(
            state.accept(true, next),
            None,
            "a removed holder cannot be reused"
        );
    }

    #[test]
    fn outline_animation_only_settles_the_current_leg_with_real_offset() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let primary = viewport(&surface, 42, "rich-editor-document-scroll");
        let other = viewport(&surface, 43, "rich-editor-document-scroll.secondary");
        let foreign = viewport(&surface, 44, "some-other-scroll");
        command(&surface, &foreign, &json!(["start", 1, 0, 450.0, false]));
        assert_eq!(y(&foreign), 0.0);
        assert!(events(&surface).is_empty());

        command(&surface, &primary, &json!(["start", 7, 0, 950.0, true]));
        let first = surface.clock() * 1000.0;
        assert_eq!(y(&primary), 0.0, "the native first frame has not moved");
        assert_eq!(applied(&primary), 0);
        advance(&surface, &primary, first, 120.0);
        let mid = y(&primary);
        assert!(mid > 0.0 && mid < 950.0);
        assert!(events(&surface).is_empty());

        command(&surface, &primary, &json!(["retarget", 7, 1, 5000.0, true]));
        command(&surface, &primary, &json!(["retarget", 7, 1, 40.0, false]));
        assert_eq!(
            y(&primary),
            mid,
            "retarget starts at the displayed position"
        );
        let second = surface.clock() * 1000.0;
        advance(&surface, &primary, second, 420.0);
        assert_eq!(y(&primary), 1600.0, "terminal offset is native-clamped");
        assert_eq!(
            events(&surface),
            [(42, SETTLED.to_owned(), json!([7, 1, 1600.0]))]
        );
        advance(&surface, &primary, second, 480.0);
        assert!(events(&surface).is_empty(), "a leg settles only once");
        assert_eq!(applied(&primary), 0);
        assert_eq!(y(&other), 0.0, "the peer view is untouched");
    }

    #[test]
    fn mounted_range_shrink_clamps_the_drawing_without_settling_early() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = viewport(&surface, 42, "rich-editor-document-scroll");
        let id = view.id();
        let raw_y = || view.state().scroll.as_ref().unwrap().y.0;
        command(&surface, &view, &json!(["start", 14, 0, 1450.0, true]));
        let start = surface.clock() * 1000.0;
        advance(&surface, &view, start, 125.0);
        assert!(raw_y() > 500.0, "the old range is still in use");
        assert!(events(&surface).is_empty());

        surface.mounter.borrow_mut().apply(
            &surface,
            &MountItem::ScrollContent {
                id,
                size: Size::new(Points(300.0), Points(900.0)),
            },
        );
        assert_eq!(raw_y(), 500.0, "a change of content clamps the drawing");
        advance(&surface, &view, start, 175.0);
        assert_eq!(raw_y(), 500.0, "an older sample cannot exceed the new end");

        surface.mounter.borrow_mut().apply(
            &surface,
            &MountItem::Frame {
                id,
                frame: Bounds::new(Point::default(), Size::new(Points(300.0), Points(540.0))),
            },
        );
        assert_eq!(raw_y(), 360.0, "a change of viewport clamps the drawing");
        advance(&surface, &view, start, 225.0);
        assert_eq!((raw_y(), y(&view)), (360.0, 360.0));
        assert!(
            events(&surface).is_empty(),
            "the original leg is still pending"
        );
        assert!(owns(&view));
        assert_eq!(applied(&view), 0);

        advance(&surface, &view, start, 340.0);
        assert_eq!((raw_y(), y(&view)), (360.0, 360.0));
        assert_eq!(
            events(&surface),
            [(42, SETTLED.to_owned(), json!([14, 0, 360.0]))]
        );
        assert_eq!(applied(&view), 0);
        advance(&surface, &view, start, 440.0);
        assert_eq!(raw_y(), 360.0);
        assert!(events(&surface).is_empty(), "the leg settled only once");
    }

    #[test]
    fn wheel_interrupts_outline_at_the_displayed_offset_and_keeps_core_accounting() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = viewport(&surface, 42, "rich-editor-document-scroll");
        command(&surface, &view, &json!(["start", 4, 0, 950.0, true]));
        let start = surface.clock() * 1000.0;
        advance(&surface, &view, start, 100.0);
        let actual = y(&view);
        assert!(actual < 950.0);
        super::super::wheel_step(&surface, &view, 0.0, 65.0);
        assert_eq!(y(&view), actual);
        assert_eq!(
            events(&surface),
            [(42, CANCELLED.to_owned(), json!([4, 0, actual]))]
        );
        command(&surface, &view, &json!(["retarget", 4, 1, 1200.0, false]));
        let wheel = surface.clock() * 1000.0;
        advance(&surface, &view, wheel, 450.0);
        assert!((y(&view) - (actual + 65.0)).abs() < 0.5);
        assert!(events(&surface).is_empty());
        assert_eq!(applied(&view), 0);

        command(&surface, &view, &json!(["start", 5, 0, 200.0, false]));
        assert_eq!(
            events(&surface),
            [(42, SETTLED.to_owned(), json!([5, 0, 200.0]))]
        );
        super::super::command(
            &surface,
            &view,
            &Command::ScrollTo {
                x: Points::ZERO,
                y: Points(350.0),
                animated: false,
            },
        );
        assert_eq!(
            events(&surface),
            [(42, CANCELLED.to_owned(), json!([5, 0, 200.0]))]
        );
        command(&surface, &view, &json!(["retarget", 5, 1, 130.0, false]));
        assert_eq!(y(&view), 350.0);
        assert_eq!(applied(&view), 1, "only the Core command counts");
    }

    #[test]
    fn removing_and_reinserting_a_view_does_not_resurrect_its_outline() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = viewport(&surface, 42, "rich-editor-document-scroll");
        let id = view.id();
        command(&surface, &view, &json!(["start", 20, 0, 800.0, true]));
        let start = surface.clock() * 1000.0;
        advance(&surface, &view, start, 100.0);
        let actual = y(&view);
        {
            let mut mount = surface.mounter.borrow_mut();
            mount.apply(&surface, &MountItem::Remove { id });
            mount.apply(
                &surface,
                &MountItem::Insert {
                    parent: ROOT_ID,
                    child: id,
                    before: None,
                },
            );
        }
        assert!(view.attached());
        assert!(!owns(&view));
        command(&surface, &view, &json!(["start", 20, 0, 125.0, false]));
        command(&surface, &view, &json!(["retarget", 20, 1, 80.0, false]));
        advance(&surface, &view, start, 500.0);
        assert_eq!(y(&view), actual);
        assert!(events(&surface).is_empty());

        command(&surface, &view, &json!(["start", 21, 0, 80.0, false]));
        assert_eq!(y(&view), 80.0);
        assert_eq!(
            events(&surface),
            [(42, SETTLED.to_owned(), json!([21, 0, 80.0]))]
        );
        assert_eq!(applied(&view), 0);
    }

    #[test]
    fn a_new_heading_takes_over_and_reduced_motion_settles_immediately() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = viewport(&surface, 42, "rich-editor-document-scroll");
        command(&surface, &view, &json!(["start", 11, 0, 550.0, true]));
        let first = surface.clock() * 1000.0;
        advance(&surface, &view, first, 100.0);
        let actual = y(&view);
        command(&surface, &view, &json!(["start", 12, 0, 800.0, true]));
        command(&surface, &view, &json!(["cancel", 11]));
        command(&surface, &view, &json!(["retarget", 11, 1, 20.0, false]));
        assert_eq!(y(&view), actual);
        assert_eq!(
            events(&surface),
            [(42, CANCELLED.to_owned(), json!([11, 0, actual]))]
        );
        let second = surface.clock() * 1000.0;
        advance(&surface, &view, second, 420.0);
        assert_eq!(
            events(&surface),
            [(42, SETTLED.to_owned(), json!([12, 0, 800.0]))]
        );

        let mut environment = surface.environment.get();
        environment.reduce_motion = true;
        surface.environment.set(environment);
        command(&surface, &view, &json!(["start", 13, 0, 110.0, true]));
        assert_eq!(y(&view), 110.0);
        assert_eq!(
            events(&surface),
            [
                (42, CANCELLED.to_owned(), json!([12, 0, 800.0])),
                (42, SETTLED.to_owned(), json!([13, 0, 110.0])),
            ]
        );
        assert_eq!(applied(&view), 0);
    }
}
