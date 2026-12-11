use nsh_core::{
    Bounds, Points,
    desktop::{Display, DisplayId, WindowMode, WindowState},
    geometry::{point, size},
};
use windows::Win32::Foundation::RECT;

/// A location read from the native window, never the desired placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Location {
    pub display: DisplayId,
    pub bounds: Bounds<Points>,
    // The HWND's DPI can lag the monitor used to project the bounds.
    scale: f32,
}

impl Location {
    pub(super) fn read(state: WindowState) -> Option<Self> {
        if !state.visible || state.minimized || state.mode != WindowMode::Normal {
            return None;
        }
        let bounds = state.bounds;
        if !bounds.origin.x.0.is_finite()
            || !bounds.origin.y.0.is_finite()
            || !bounds.size.width.0.is_finite()
            || !bounds.size.height.0.is_finite()
            || bounds.size.width.0 <= 0.0
            || bounds.size.height.0 <= 0.0
        {
            return None;
        }
        Some(Self {
            display: state.display?,
            bounds,
            scale: state.scale_factor,
        })
    }

    pub(super) fn same_position(self, other: Self) -> bool {
        self.display == other.display && self.bounds == other.bounds
    }

    pub(super) fn at_display_scale(self, display: &Display) -> bool {
        self.scale == display.scale_factor
    }
}

#[derive(Clone, Copy)]
pub(super) struct DeferredReport {
    current: Location,
    before_move: Option<Location>,
    dpi_resize: Option<DpiResizeLayout>,
}

impl DeferredReport {
    pub(super) fn before_move_if_current(self, current: Option<Location>) -> Option<Location> {
        self.before_move.filter(|_| {
            current.is_some_and(|current| {
                if self.dpi_resize.is_some() {
                    current == self.current
                } else {
                    current.same_position(self.current)
                }
            })
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
struct DpiDrag {
    generation: u64,
    before: Location,
    target: DisplayId,
    native: RECT,
    target_scale: f32,
}

#[derive(Clone, Copy)]
struct DpiResizeLayout {
    ticket: usize,
    native: RECT,
}

#[derive(Clone, Copy)]
pub(super) struct DpiResize {
    drag: DpiDrag,
    previous_ticket: Option<usize>,
}

/// The size reported to the engine may already be native while its child
/// frames still describe the prior client. Only the latest layout may recheck.
#[derive(Default)]
pub(super) struct LayoutReadback {
    ticket: Option<usize>,
    deferred: Option<DeferredReport>,
    dpi_drag: Option<DpiDrag>,
    drag_generation: u64,
}

impl LayoutReadback {
    pub(super) fn pending(&self) -> bool {
        self.ticket.is_some()
    }

    pub(super) fn begin(&mut self, ticket: usize) {
        if let Some(report) = &mut self.deferred
            && report
                .dpi_resize
                .is_some_and(|bound| bound.ticket != ticket)
        {
            report.before_move = None;
            report.dpi_resize = None;
        }
        self.ticket = Some(ticket);
    }

    pub(super) fn awaits(&self, ticket: usize) -> bool {
        self.ticket == Some(ticket)
    }

    pub(super) fn defer(&mut self, current: Location, before_move: Option<Location>) {
        if before_move.is_some()
            || self
                .deferred
                .is_none_or(|report| !report.current.same_position(current))
        {
            if self.dpi_drag.is_some_and(|drag| {
                current.display != drag.target
                    || before_move.is_some_and(|before| before != drag.before)
            }) {
                self.dpi_drag = None;
            }
            self.deferred = Some(DeferredReport {
                current,
                before_move,
                dpi_resize: None,
            });
        }
    }

    pub(super) fn cancel_dpi_drag(&mut self) {
        self.dpi_drag = None;
        if let Some(report) = &mut self.deferred
            && report.dpi_resize.take().is_some()
        {
            report.before_move = None;
        }
    }

    pub(super) fn note_dpi_drag(
        &mut self,
        before: Location,
        landing: Location,
        native: RECT,
        target: &Display,
    ) -> bool {
        if before.display == landing.display
            || landing.display != target.id
            || landing.at_display_scale(target)
        {
            return false;
        }
        self.defer(landing, Some(before));
        self.drag_generation = self.drag_generation.wrapping_add(1);
        self.dpi_drag = Some(DpiDrag {
            generation: self.drag_generation,
            before,
            target: landing.display,
            native,
            target_scale: target.scale_factor,
        });
        true
    }

    pub(super) fn start_dpi_resize(
        &self,
        current: Location,
        native: RECT,
        scale: f32,
    ) -> Option<DpiResize> {
        let drag = self.dpi_drag?;
        (current.display == drag.target
            && native == drag.native
            && scale == drag.target_scale
            && self.has_deferred_drag(drag))
        .then_some(DpiResize {
            drag,
            previous_ticket: self.ticket,
        })
    }

    pub(super) fn finish_dpi_resize(
        &mut self,
        resize: DpiResize,
        actual: Option<Location>,
        native: RECT,
    ) {
        let drag = resize.drag;
        if self.dpi_drag != Some(drag) {
            return;
        }
        self.dpi_drag = None;
        let Some(ticket) = self
            .ticket
            .filter(|&ticket| Some(ticket) != resize.previous_ticket)
        else {
            return;
        };
        let Some(actual) = actual
            .filter(|actual| actual.display == drag.target && actual.scale == drag.target_scale)
        else {
            return;
        };
        if self.has_deferred_drag(drag) {
            self.deferred = Some(DeferredReport {
                current: actual,
                before_move: Some(drag.before),
                dpi_resize: Some(DpiResizeLayout { ticket, native }),
            });
        }
    }

    fn has_deferred_drag(&self, drag: DpiDrag) -> bool {
        self.deferred.is_some_and(|report| {
            report.current.display == drag.target && report.before_move == Some(drag.before)
        })
    }

    /// DWM can update visible borders without moving the actual HWND.
    pub(super) fn read_dpi_position(
        &mut self,
        current: Location,
        read_native: impl FnOnce() -> Option<RECT>,
    ) {
        let bound = self.deferred.and_then(|report| report.dpi_resize);
        if self.dpi_drag.is_none() && bound.is_none() {
            return;
        }
        let native = read_native();
        if let Some(drag) = self.dpi_drag {
            if current.display != drag.target || native != Some(drag.native) {
                self.dpi_drag = None;
                if let Some(report) = &mut self.deferred
                    && report.before_move == Some(drag.before)
                {
                    report.before_move = None;
                }
            } else if self.has_deferred_drag(drag)
                && let Some(report) = &mut self.deferred
            {
                report.current = current;
            }
        }
        if let Some(bound) = bound
            && let Some(report) = &mut self.deferred
        {
            if native == Some(bound.native)
                && current.display == report.current.display
                && current.scale == report.current.scale
            {
                report.current = current;
            } else {
                report.before_move = None;
                report.dpi_resize = None;
            }
        }
    }

    pub(super) fn begin_native_drag(
        &mut self,
        current: Location,
        read_native: impl FnOnce() -> Option<RECT>,
    ) -> Option<RECT> {
        self.dpi_drag = None;
        self.deferred.and_then(|report| report.dpi_resize)?;
        let native = read_native();
        self.read_dpi_position(current, || native);
        self.deferred.and_then(|report| report.dpi_resize)?;
        native
    }

    pub(super) fn end_native_drag(
        &mut self,
        before: Location,
        native_before: RECT,
        actual: Option<(Location, RECT)>,
    ) {
        if let Some((current, native)) = actual
            && native != native_before
        {
            self.defer(current, Some(before));
        }
    }

    pub(super) fn committed(&mut self, ticket: usize) -> bool {
        if !self.awaits(ticket) {
            return false;
        }
        self.ticket = None;
        self.deferred.is_some()
    }

    pub(super) fn take_ready(&mut self) -> Option<DeferredReport> {
        if self.pending() {
            return None;
        }
        self.deferred.take()
    }

    /// A native drag remains deliberate if only its destination DPI is late.
    pub(super) fn position_intent(
        &mut self,
        current: Location,
        before_move: Option<Location>,
        at_display_scale: bool,
    ) -> Option<bool> {
        let deferred = self.take_ready();
        let before_move = before_move.or_else(|| {
            deferred
                .filter(|report| report.dpi_resize.is_none() || at_display_scale)
                .and_then(|report| report.before_move_if_current(Some(current)))
        });
        let deliberate = before_move.is_some();
        if deliberate && !at_display_scale {
            self.defer(current, before_move);
            return None;
        }
        self.dpi_drag = None;
        Some(deliberate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WorkArea {
    display: DisplayId,
    screen: Bounds<Points>,
    work: Bounds<Points>,
    scale: f32,
}

impl From<&Display> for WorkArea {
    fn from(display: &Display) -> Self {
        Self {
            display: display.id,
            screen: display.bounds,
            work: display.visible_bounds,
            scale: display.scale_factor,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Decision {
    Publish,
    Hold,
    Fit(Location),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PendingFit {
    area: WorkArea,
    expected: Location,
    follow_up: bool,
    rejected_at: Option<Location>,
}

impl PendingFit {
    fn matches(&self, current: Location) -> bool {
        let expected = self.expected.bounds;
        let actual = current.bounds;
        // A requested DIP edge is rounded in the native monitor's pixels.
        let pixel = 1.0 / self.area.scale;
        current.display == self.expected.display
            && current.scale == self.expected.scale
            && (actual.origin.x.0 - expected.origin.x.0).abs() <= pixel
            && (actual.origin.y.0 - expected.origin.y.0).abs() <= pixel
            && (actual.size.width.0 - expected.size.width.0).abs() <= pixel
            && (actual.size.height.0 - expected.size.height.0).abs() <= pixel
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum TopologyGuard {
    #[default]
    Ordinary,
    WatchingForLatePosition,
    Corrected,
}

#[derive(Default)]
pub(super) struct Tracker {
    anchor: Option<(WorkArea, Location)>,
    pending: Option<PendingFit>,
    guard: TopologyGuard,
}

impl Tracker {
    /// A native input loop or a placement dispatched by our app confirmed a
    /// move. An ordinary position notification does not carry that intent.
    pub(super) fn observe(
        &mut self,
        current: Location,
        displays: &[Display],
        deliberate_move: bool,
        controls_reachable: impl FnOnce(&Display) -> Option<bool>,
    ) -> Decision {
        let current_display = displays
            .iter()
            .find(|display| display.id == current.display);
        let at_display_scale =
            current_display.is_none_or(|display| current.at_display_scale(display));
        let Some((previous_area, previous)) = self.anchor else {
            let Some(display) = current_display.filter(|_| at_display_scale) else {
                return Decision::Hold;
            };
            self.confirm(current, display.into());
            return Decision::Publish;
        };
        let previous_display = displays
            .iter()
            .find(|display| display.id == previous.display);
        let Some(target) = previous_display.or_else(|| {
            displays
                .iter()
                .find(|display| display.primary)
                .or(displays.first())
        }) else {
            return Decision::Hold;
        };
        let area = WorkArea::from(target);

        if self.pending.is_some()
            && deliberate_move
            && let Some(display) = current_display
        {
            if !at_display_scale {
                return Decision::Hold;
            }
            if current.bounds.is_contained_within(&display.visible_bounds)
                || controls_reachable(display) == Some(true)
            {
                self.confirm(current, display.into());
                return Decision::Publish;
            }
            return Decision::Hold;
        }

        if let Some(pending) = self.pending
            && pending.area == area
        {
            if !at_display_scale {
                return Decision::Hold;
            }
            let moved_after_rejection = pending
                .rejected_at
                .is_some_and(|at| !at.same_position(current));
            let on_target = current.display == area.display;
            let exact = pending.matches(current);
            let reachable = if on_target && (exact || moved_after_rejection) {
                if current.bounds.is_contained_within(&area.work) {
                    Some(true)
                } else {
                    controls_reachable(target)
                }
            } else {
                None
            };
            if reachable == Some(true) {
                // A confirmed match ends the original request. After a hard
                // failure, a different reachable landing also needs no move.
                self.settle_topology(current, area, pending.follow_up);
                return Decision::Publish;
            }
            if moved_after_rejection
                && !pending.follow_up
                && (!on_target || reachable == Some(false))
            {
                return self.fit(area, pending.expected.bounds, true);
            }
            return Decision::Hold;
        }

        if previous_display.is_none() {
            let fitted = fit(previous.bounds, area.work, true);
            let expected = Location {
                display: area.display,
                bounds: fitted,
                scale: area.scale,
            };
            if self.pending.is_none()
                && current == expected
                && current.bounds.is_contained_within(&area.work)
            {
                self.settle_topology(current, area, false);
                return Decision::Publish;
            }
            return self.fit(area, fitted, false);
        }

        // A live HWND can briefly report a new monitor and its old DPI.
        if !at_display_scale {
            return Decision::Hold;
        }

        if area != previous_area {
            if deliberate_move
                && current.display != target.id
                && let Some(display) = current_display
                && current.bounds.is_contained_within(&display.visible_bounds)
            {
                self.confirm(current, display.into());
                return Decision::Publish;
            }
            if current.display == target.id && current.bounds.is_contained_within(&area.work) {
                self.confirm(current, area);
                self.guard = TopologyGuard::WatchingForLatePosition;
                return Decision::Publish;
            }
            match controls_reachable(target) {
                Some(true) => {
                    if current.display == target.id {
                        self.confirm(current, area);
                    } else {
                        self.confirm(previous, area);
                    }
                    self.guard = TopologyGuard::WatchingForLatePosition;
                    return if current.display == target.id {
                        Decision::Publish
                    } else {
                        Decision::Hold
                    };
                }
                Some(false) => {
                    let bounds = if current.display == target.id {
                        current.bounds
                    } else {
                        previous.bounds
                    };
                    return self.fit(area, fit(bounds, area.work, false), false);
                }
                None => return Decision::Hold,
            }
        }

        if deliberate_move {
            if let Some(display) = current_display {
                self.confirm(current, display.into());
                return Decision::Publish;
            }
        }

        // The former display can reappear before an earlier fit is confirmed.
        if self.pending.is_some_and(|pending| pending.area != area) {
            self.pending = None;
        }
        if current_display.is_none() {
            return Decision::Hold;
        }
        if self.guard != TopologyGuard::Ordinary {
            if current.display != previous.display {
                return Decision::Hold;
            }
            if !current.bounds.is_contained_within(&area.work) {
                match controls_reachable(target) {
                    Some(true) => {}
                    Some(false) if self.guard == TopologyGuard::WatchingForLatePosition => {
                        return self.fit(area, fit(previous.bounds, area.work, false), true);
                    }
                    _ => return Decision::Hold,
                }
            }
        }
        // Before a recovery, ordinary placements remain observable. A
        // passive report still does not promote that location to the anchor.
        Decision::Publish
    }

    pub(super) fn can_publish_without_location(&self, display: Option<DisplayId>) -> bool {
        self.pending.is_none()
            && (self.guard == TopologyGuard::Ordinary
                || self
                    .anchor
                    .is_some_and(|(_, anchor)| display == Some(anchor.display)))
    }

    fn confirm(&mut self, current: Location, area: WorkArea) {
        self.anchor = Some((area, current));
        self.pending = None;
        self.guard = TopologyGuard::Ordinary;
    }

    fn settle_topology(&mut self, current: Location, area: WorkArea, follow_up: bool) {
        self.confirm(current, area);
        self.guard = if follow_up {
            TopologyGuard::Corrected
        } else {
            TopologyGuard::WatchingForLatePosition
        };
    }

    fn fit(&mut self, area: WorkArea, bounds: Bounds<Points>, follow_up: bool) -> Decision {
        let expected = Location {
            display: area.display,
            bounds,
            scale: area.scale,
        };
        self.pending = Some(PendingFit {
            area,
            expected,
            follow_up,
            rejected_at: None,
        });
        Decision::Fit(expected)
    }

    pub(super) fn fit_rejected(&mut self, request: Location, observed: Location) {
        if let Some(pending) = &mut self.pending
            && pending.expected == request
        {
            pending.rejected_at = Some(observed);
        }
    }

    /// Completes a move after the HWND's native outer rectangle was read
    /// back at the exact rectangle submitted by this call.
    pub(super) fn confirm_fit(
        &mut self,
        current: Location,
        display: &Display,
        controls_reachable: impl FnOnce() -> Option<bool>,
    ) -> bool {
        let Some(pending) = self.pending else {
            return false;
        };
        let area = pending.area;
        if WorkArea::from(display) != area
            || !pending.matches(current)
            || (!current.bounds.is_contained_within(&area.work)
                && controls_reachable() != Some(true))
        {
            return false;
        }
        self.settle_topology(current, area, pending.follow_up);
        true
    }
}

fn fit(bounds: Bounds<Points>, area: Bounds<Points>, center: bool) -> Bounds<Points> {
    let width = bounds.size.width.0.min(area.size.width.0);
    let height = bounds.size.height.0.min(area.size.height.0);
    let place = |at: Points, start: Points, free: f32| {
        if center {
            Points(start.0 + free / 2.0)
        } else {
            Points(at.0.max(start.0).min(start.0 + free))
        }
    };
    Bounds::new(
        point(
            place(bounds.origin.x, area.origin.x, area.size.width.0 - width),
            place(bounds.origin.y, area.origin.y, area.size.height.0 - height),
        ),
        size(Points(width), Points(height)),
    )
}

/// A raw position may still be provisional. Its lifecycle is current;
/// keep the prior geometry and placement together until they are confirmed.
pub(super) fn state_during_hold(last: WindowState, observed: WindowState) -> Option<WindowState> {
    let mut state = last;
    state.focused = observed.focused;
    state.visible = observed.visible;
    state.minimized = observed.minimized;
    state.mode = observed.mode;
    (state != last).then_some(state)
}

pub(super) fn accessible_drag_band(
    work: Bounds<Points>,
    client: Bounds<Points>,
    close: Bounds<Points>,
    drag: Bounds<Points>,
) -> Option<Bounds<Points>> {
    let available = work.intersect(&client);
    (close.is_contained_within(&available) && available.intersects(&drag))
        .then(|| available.intersect(&drag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::desktop::WindowPlacement;

    const PRIMARY: DisplayId = DisplayId(1);
    const DETACHED: DisplayId = DisplayId(42);
    const SURVIVOR: DisplayId = DisplayId(84);

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
        Bounds::new(
            point(Points(x), Points(y)),
            size(Points(width), Points(height)),
        )
    }

    fn displays() -> [Display; 3] {
        let primary = rect(0.0, 0.0, 800.0, 600.0);
        let detached = rect(800.0, 0.0, 1600.0, 1100.0);
        let survivor = rect(-800.0, 0.0, 800.0, 600.0);
        [
            Display::new(PRIMARY, primary, primary, true),
            Display::new(DETACHED, detached, detached, false),
            Display::new(SURVIVOR, survivor, survivor, false),
        ]
    }

    fn at(display: DisplayId, bounds: Bounds<Points>) -> Location {
        native_at(display, bounds, 1.0)
    }

    fn native_at(display: DisplayId, bounds: Bounds<Points>, scale: f32) -> Location {
        let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        state.display = Some(display);
        state.scale_factor = scale;
        Location::read(state).expect("a visible normal HWND")
    }

    fn cross_dpi_fit() -> (Tracker, [Display; 2], Location, Location) {
        let mut before = displays();
        before[0].scale_factor = 1.5;
        let after = [before[0].clone(), before[2].clone()];
        let original = native_at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0), 1.0);
        let provisional = native_at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0), 1.0);
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        let Decision::Fit(request) = tracker.observe(provisional, &after, false, |_| panic!())
        else {
            panic!("detaching the 100% screen must request a fit on the 150% primary");
        };
        assert_eq!(request.display, PRIMARY);
        assert_eq!(request.bounds, after[0].visible_bounds);
        (tracker, after, original, request)
    }

    #[test]
    fn immediate_fit_readback_waits_for_the_target_dpi() {
        let (mut tracker, displays, original, request) = cross_dpi_fit();
        let primary = &displays[0];
        let stale = native_at(PRIMARY, request.bounds, 1.0);
        let ready = native_at(PRIMARY, request.bounds, 1.5);

        assert!(
            !tracker.confirm_fit(stale, primary, || panic!()),
            "immediate readback published the target geometry at the source DPI"
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(tracker.pending.unwrap().expected, request);
        assert!(tracker.confirm_fit(ready, primary, || panic!()));
        assert_eq!(tracker.anchor.unwrap().1, ready);
        assert!(tracker.pending.is_none());
        assert_eq!(
            tracker.observe(stale, &displays, false, |_| panic!()),
            Decision::Hold
        );
    }

    #[test]
    fn deferred_fit_readback_waits_for_the_target_dpi_without_another_move() {
        let (mut tracker, displays, original, request) = cross_dpi_fit();
        let stale = native_at(PRIMARY, request.bounds, 1.0);
        let ready = native_at(PRIMARY, request.bounds, 1.5);

        for _ in 0..2 {
            assert_eq!(
                tracker.observe(stale, &displays, false, |_| panic!()),
                Decision::Hold,
                "deferred readback published the target geometry at the source DPI"
            );
            assert_eq!(tracker.anchor.unwrap().1, original);
            assert_eq!(tracker.pending.unwrap().expected, request);
        }
        assert_eq!(
            tracker.observe(ready, &displays, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, ready);
        assert!(tracker.pending.is_none());
    }

    #[test]
    fn a_rejected_fit_waits_for_target_dpi_even_if_a_different_landing_is_reachable() {
        let (mut tracker, displays, original, request) = cross_dpi_fit();
        let rejected = native_at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0), 1.0);
        let landing = rect(10.0, 10.0, 750.0, 570.0);
        let stale = native_at(PRIMARY, landing, 1.0);
        let ready = native_at(PRIMARY, landing, 1.5);
        tracker.fit_rejected(request, rejected);

        assert_eq!(
            tracker.observe(stale, &displays, false, |_| panic!()),
            Decision::Hold,
            "a post-rejection landing published before the target DPI arrived"
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(tracker.pending.unwrap().rejected_at, Some(rejected));
        assert_eq!(
            tracker.observe(ready, &displays, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, ready);
        assert!(tracker.pending.is_none());
    }

    #[test]
    fn a_dpi_update_alone_does_not_retry_a_rejected_fit() {
        let (mut tracker, displays, original, request) = cross_dpi_fit();
        let same_bounds = rect(-780.0, 24.0, 720.0, 560.0);
        let rejected = native_at(SURVIVOR, same_bounds, 1.5);
        let dpi_updated = native_at(SURVIVOR, same_bounds, 1.0);
        let moved = native_at(SURVIVOR, rect(-776.0, 24.0, 720.0, 560.0), 1.0);
        tracker.fit_rejected(request, rejected);
        assert_eq!(
            tracker.observe(dpi_updated, &displays, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(
            tracker.observe(moved, &displays, false, |_| panic!()),
            Decision::Fit(request)
        );
    }

    #[test]
    fn a_latest_target_dpi_rejects_the_old_dpi_even_for_the_same_rectangle() {
        let (mut tracker, mut displays, original, old_request) = cross_dpi_fit();
        displays[0].scale_factor = 1.25;
        let provisional = native_at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0), 1.0);
        let Decision::Fit(latest_request) =
            tracker.observe(provisional, &displays, false, |_| panic!())
        else {
            panic!("the latest work area scale must replace the old fit");
        };
        assert_eq!(latest_request.bounds, old_request.bounds);

        let previous_dpi = native_at(PRIMARY, latest_request.bounds, 1.5);
        let latest_dpi = native_at(PRIMARY, latest_request.bounds, 1.25);
        assert!(
            !tracker.confirm_fit(previous_dpi, &displays[0], || panic!()),
            "a former scale confirmed the replacement fit"
        );
        assert_eq!(
            tracker.observe(previous_dpi, &displays, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(
            tracker.observe(latest_dpi, &displays, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, latest_dpi);
    }

    #[test]
    fn a_deferred_deliberate_move_survives_the_same_position_receiving_its_dpi() {
        let (mut tracker, mut displays, original, request) = cross_dpi_fit();
        displays[1].scale_factor = 1.25;
        let bounds = rect(-700.0, 34.0, 500.0, 400.0);
        let stale = native_at(SURVIVOR, bounds, 1.0);
        let ready = native_at(SURVIVOR, bounds, 1.25);
        let mut layout = LayoutReadback::default();
        layout.begin(1);
        layout.defer(stale, Some(original));
        layout.defer(ready, None);
        assert!(layout.committed(1));
        let report = layout.take_ready().unwrap();
        assert_eq!(report.before_move_if_current(Some(ready)), Some(original));

        assert_eq!(
            tracker.observe(stale, &displays, true, |_| panic!()),
            Decision::Hold,
            "a deliberate move still needs the destination's DPI"
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(tracker.pending.unwrap().expected, request);
        assert_eq!(
            tracker.observe(ready, &displays, true, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, ready);
        assert!(tracker.pending.is_none());
    }

    #[test]
    fn layout_ack_replays_a_deliberate_move_only_after_target_dpi_is_ready() {
        let mut screens = displays();
        screens[2].scale_factor = 1.25;
        let original = native_at(DETACHED, rect(880.0, 40.0, 560.0, 420.0), 1.0);
        let bounds = rect(-704.0, 42.0, 560.0, 420.0);
        let stale = native_at(SURVIVOR, bounds, 1.0);
        let ready = native_at(SURVIVOR, bounds, 1.25);
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );

        let mut layout = LayoutReadback::default();
        layout.begin(1);
        layout.defer(stale, Some(original));
        assert!(layout.committed(1));
        assert_eq!(
            layout.position_intent(stale, None, stale.at_display_scale(&screens[2])),
            None
        );
        assert_eq!(tracker.anchor.unwrap().1, original);

        layout.begin(2);
        assert!(!layout.committed(1));
        assert!(layout.committed(2));
        let deliberate = layout.position_intent(ready, None, ready.at_display_scale(&screens[2]));
        assert_eq!(deliberate, Some(true));
        assert_eq!(
            tracker.observe(ready, &screens, deliberate.unwrap(), |_| panic!()),
            Decision::Publish
        );
        assert_eq!(layout.position_intent(ready, None, true), Some(false));
        let remaining = [screens[0].clone(), screens[2].clone()];
        assert_eq!(
            tracker.observe(ready, &remaining, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, ready);
        assert!(tracker.pending.is_none());
    }

    #[test]
    fn changing_work_area_on_the_same_display_waits_for_its_new_dpi() {
        let mut screens = displays();
        let bounds = rect(30.0, 45.0, 500.0, 400.0);
        let original = native_at(PRIMARY, bounds, 1.0);
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );
        screens[0].visible_bounds = rect(0.0, 0.0, 700.0, 500.0);
        screens[0].scale_factor = 1.5;
        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert!(tracker.pending.is_none());
        let ready = native_at(PRIMARY, bounds, 1.5);
        assert_eq!(
            tracker.observe(ready, &screens, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, ready);
    }

    #[test]
    fn a_native_landing_shortcuts_the_fit_only_at_the_target_dpi() {
        let mut before = displays();
        before[0].scale_factor = 1.5;
        let after = [before[0].clone(), before[2].clone()];
        let original = native_at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0), 1.0);
        let bounds = after[0].visible_bounds;
        let ready = native_at(PRIMARY, bounds, 1.5);
        for scale in [1.0, 1.5] {
            let mut tracker = Tracker::default();
            assert_eq!(
                tracker.observe(original, &before, false, |_| panic!()),
                Decision::Publish
            );
            let landing = native_at(PRIMARY, bounds, scale);
            let observed = tracker.observe(landing, &after, false, |_| panic!());
            if scale == 1.5 {
                assert_eq!(observed, Decision::Publish);
                assert_eq!(tracker.anchor.unwrap().1, ready);
            } else {
                assert_eq!(observed, Decision::Fit(ready));
                assert_eq!(tracker.anchor.unwrap().1, original);
                assert_eq!(
                    tracker.observe(landing, &after, false, |_| panic!()),
                    Decision::Hold
                );
            }
        }
    }

    fn cross_dpi_drag_with_pending_layout()
    -> (Tracker, LayoutReadback, [Display; 3], Location, Location) {
        let mut screens = displays();
        screens[2].scale_factor = 1.5;
        let original = native_at(DETACHED, rect(880.0, 40.0, 400.0, 350.0), 1.0);
        let stale = native_at(SURVIVOR, rect(-750.0, 40.0, 400.0, 350.0), 1.0);
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );
        let mut layout = LayoutReadback::default();
        layout.note_dpi_drag(original, stale, NATIVE_DRAG_LANDING, &screens[2]);
        layout.begin(1);
        layout.defer(stale, Some(original));
        (tracker, layout, screens, original, stale)
    }

    #[test]
    fn dpi_suggested_resize_preserves_the_cross_monitor_drag_anchor() {
        let (mut tracker, mut layout, screens, original, stale) =
            cross_dpi_drag_with_pending_layout();
        assert!(layout.committed(1));
        assert_eq!(
            layout.position_intent(stale, None, stale.at_display_scale(&screens[2])),
            None
        );
        assert_eq!(tracker.anchor.unwrap().1, original);

        // The suggested outer resize was applied to the same HWND on T.
        // Its resulting visible DIP bounds differ from the exit-drag read.
        let placed = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        let before_native_resize = native_at(SURVIVOR, stale.bounds, 1.5);
        let resize = layout
            .start_dpi_resize(before_native_resize, NATIVE_DRAG_LANDING, 1.5)
            .unwrap();
        layout.begin(2);
        layout.finish_dpi_resize(resize, Some(placed), NATIVE_DPI_PLACEMENT);
        assert!(
            !layout.committed(1),
            "the old layout cannot acknowledge the resize"
        );
        assert!(layout.committed(2));
        let deliberate = layout.position_intent(placed, None, true).unwrap();
        assert_eq!(
            tracker.observe(placed, &screens, deliberate, |_| panic!()),
            Decision::Publish
        );

        let remaining = [screens[0].clone(), screens[2].clone()];
        assert_eq!(
            tracker.observe(placed, &remaining, false, |_| panic!()),
            Decision::Publish,
            "removing S after the completed drag must keep the window on T"
        );
        assert_eq!(tracker.anchor.unwrap().1, placed);
        assert_eq!(layout.position_intent(placed, None, true), Some(false));
    }

    #[test]
    fn an_unattributed_resize_must_not_inherit_the_cross_monitor_drag() {
        let (mut tracker, mut layout, screens, original, _) = cross_dpi_drag_with_pending_layout();
        let displaced = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        layout.begin(2);
        layout.defer(displaced, None);
        assert!(!layout.committed(1));
        assert!(layout.committed(2));
        let deliberate = layout.position_intent(displaced, None, true).unwrap();
        assert!(!deliberate);
        assert_eq!(
            tracker.observe(displaced, &screens, deliberate, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
    }

    #[test]
    fn a_different_landing_display_must_not_inherit_the_cross_monitor_drag() {
        let (mut tracker, mut layout, screens, original, stale) =
            cross_dpi_drag_with_pending_layout();
        let displaced = native_at(PRIMARY, rect(14.0, 60.0, 600.0, 480.0), 1.0);
        let resize = layout
            .start_dpi_resize(stale, NATIVE_DRAG_LANDING, 1.5)
            .unwrap();
        layout.begin(2);
        layout.finish_dpi_resize(resize, Some(displaced), NATIVE_DPI_PLACEMENT);
        layout.defer(displaced, None);
        assert!(!layout.committed(1));
        assert!(layout.committed(2));
        let deliberate = layout.position_intent(displaced, None, true).unwrap();
        assert!(!deliberate);
        assert_eq!(
            tracker.observe(displaced, &screens, deliberate, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
    }

    #[test]
    fn dpi_suggested_resize_requires_its_own_layout_ticket_and_native_readback() {
        let placed = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        for (new_ticket, actual) in [
            (false, Some(placed)),
            (true, None),
            (true, Some(native_at(SURVIVOR, placed.bounds, 1.0))),
        ] {
            let (_, mut layout, _, _, stale) = cross_dpi_drag_with_pending_layout();
            assert!(
                layout
                    .start_dpi_resize(stale, NATIVE_DRAG_LANDING, 1.25)
                    .is_none()
            );
            let resize = layout
                .start_dpi_resize(stale, NATIVE_DRAG_LANDING, 1.5)
                .unwrap();
            if new_ticket {
                layout.begin(2);
            }
            layout.finish_dpi_resize(resize, actual, NATIVE_DPI_PLACEMENT);
            assert!(layout.committed(if new_ticket { 2 } else { 1 }));
            assert_eq!(layout.position_intent(placed, None, true), Some(false));
        }
    }

    #[test]
    fn newer_layout_or_new_drag_cannot_consume_a_previous_dpi_resize() {
        let placed = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        for new_drag in [false, true] {
            let (_, mut layout, screens, original, stale) = cross_dpi_drag_with_pending_layout();
            let resize = layout
                .start_dpi_resize(stale, NATIVE_DRAG_LANDING, 1.5)
                .unwrap();
            layout.begin(2);
            if new_drag {
                layout.cancel_dpi_drag();
                layout.note_dpi_drag(original, stale, NATIVE_DRAG_LANDING, &screens[2]);
                layout.defer(stale, Some(original));
            }
            layout.finish_dpi_resize(resize, Some(placed), NATIVE_DPI_PLACEMENT);
            if new_drag {
                assert!(layout.committed(2));
            } else {
                layout.begin(3);
                assert!(!layout.committed(2));
                assert!(layout.committed(3));
            }
            assert_eq!(layout.position_intent(placed, None, true), Some(false));
        }
    }

    #[test]
    fn a_passive_move_after_the_dpi_resize_cannot_use_its_layout_ticket() {
        let (_, mut layout, _, _, stale) = cross_dpi_drag_with_pending_layout();
        let placed = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        let displaced = native_at(SURVIVOR, rect(-718.0, 50.0, 600.0, 480.0), 1.5);
        let resize = layout
            .start_dpi_resize(stale, NATIVE_DRAG_LANDING, 1.5)
            .unwrap();
        layout.begin(2);
        layout.finish_dpi_resize(resize, Some(placed), NATIVE_DPI_PLACEMENT);
        layout.defer(displaced, None);
        assert!(layout.committed(2));
        assert_eq!(layout.position_intent(displaced, None, true), Some(false));
    }

    const NATIVE_DRAG_LANDING: RECT = RECT {
        left: -1125,
        top: 60,
        right: -525,
        bottom: 585,
    };
    const NATIVE_DPI_PLACEMENT: RECT = RECT {
        left: -1095,
        top: 75,
        right: -195,
        bottom: 795,
    };

    fn start_test_dpi_resize(
        layout: &LayoutReadback,
        visible: Location,
        native: RECT,
    ) -> Option<DpiResize> {
        layout.start_dpi_resize(visible, native, 1.5)
    }

    fn bound_test_dpi_resize() -> (LayoutReadback, Location) {
        let (_, mut layout, _, _, stale) = cross_dpi_drag_with_pending_layout();
        let placed = native_at(SURVIVOR, rect(-730.0, 50.0, 600.0, 480.0), 1.5);
        let resize = start_test_dpi_resize(&layout, stale, NATIVE_DRAG_LANDING).unwrap();
        layout.begin(2);
        layout.finish_dpi_resize(resize, Some(placed), NATIVE_DPI_PLACEMENT);
        (layout, placed)
    }

    fn report_test_dpi_placement(layout: &mut LayoutReadback, visible: Location, native: RECT) {
        layout.read_dpi_position(visible, || Some(native));
        layout.defer(visible, None);
    }

    fn start_second_test_drag(layout: &mut LayoutReadback, visible: Location, native: RECT) {
        assert_eq!(
            layout.begin_native_drag(visible, || Some(native)),
            Some(native)
        );
    }

    #[test]
    fn dwm_only_bounds_change_before_dpi_message_keeps_the_drag() {
        let (_, layout, _, _, _) = cross_dpi_drag_with_pending_layout();
        let visible = native_at(SURVIVOR, rect(-746.0, 41.0, 394.0, 346.0), 1.5);
        assert!(start_test_dpi_resize(&layout, visible, NATIVE_DPI_PLACEMENT).is_none());
        assert!(
            start_test_dpi_resize(&layout, visible, NATIVE_DRAG_LANDING).is_some(),
            "unchanged native drag bounds must admit the DPI resize despite changed DWM edges"
        );
    }

    #[test]
    fn dwm_only_bounds_change_at_layout_ack_keeps_the_drag() {
        let (mut layout, _) = bound_test_dpi_resize();
        let visible = native_at(SURVIVOR, rect(-726.0, 51.0, 594.0, 476.0), 1.5);
        report_test_dpi_placement(&mut layout, visible, NATIVE_DPI_PLACEMENT);
        assert!(layout.committed(2));
        assert_eq!(
            layout.position_intent(visible, None, true),
            Some(true),
            "unchanged native placement must keep the drag after DWM edges changed"
        );
    }

    #[test]
    fn moved_native_frame_at_layout_ack_drops_the_drag_even_if_visible_bounds_match() {
        let (mut layout, placed) = bound_test_dpi_resize();
        let displaced = RECT {
            right: NATIVE_DPI_PLACEMENT.right + 1,
            ..NATIVE_DPI_PLACEMENT
        };
        report_test_dpi_placement(&mut layout, placed, displaced);
        assert!(layout.committed(2));
        assert_eq!(
            layout.position_intent(placed, None, true),
            Some(false),
            "a changed native frame must revoke the DPI drag despite matching visible bounds"
        );
    }

    #[test]
    fn layout_ack_during_a_second_noop_drag_preserves_the_bound_dpi_drag() {
        let (mut layout, placed) = bound_test_dpi_resize();
        start_second_test_drag(&mut layout, placed, NATIVE_DPI_PLACEMENT);
        assert!(layout.committed(2));
        // Sizing blocks the report at ACK time. The later sizing exit reads
        // the same bounds as its start and supplies no new deliberate move.
        assert_eq!(
            layout.position_intent(placed, None, true),
            Some(true),
            "a second sizing loop with unchanged native bounds must keep the first drag"
        );
    }

    #[test]
    fn a_second_drag_with_changed_native_bounds_replaces_the_bound_dpi_drag() {
        let (mut layout, placed) = bound_test_dpi_resize();
        let before = layout
            .begin_native_drag(placed, || Some(NATIVE_DPI_PLACEMENT))
            .unwrap();
        assert!(layout.committed(2));
        let displaced = RECT {
            left: NATIVE_DPI_PLACEMENT.left + 1,
            ..NATIVE_DPI_PLACEMENT
        };
        layout.end_native_drag(placed, before, Some((placed, displaced)));
        layout.read_dpi_position(placed, || Some(displaced));
        let report = layout.take_ready().unwrap();
        assert_eq!(report.before_move_if_current(Some(placed)), Some(placed));
    }

    #[test]
    fn pending_geometry_preserves_actual_focus_visibility_and_minimization() {
        let confirmed = rect(0.0, 0.0, 800.0, 600.0);
        let stale = rect(-780.0, 24.0, 720.0, 560.0);
        let mut last = WindowState::new(
            confirmed,
            WindowPlacement::new(WindowMode::Normal, confirmed),
        );
        last.content_bounds = rect(1.0, 1.0, 798.0, 598.0);
        last.display = Some(PRIMARY);
        last.focused = true;
        last.scale_factor = 1.25;

        let mut observed = WindowState::new(stale, WindowPlacement::new(WindowMode::Normal, stale));
        observed.display = Some(SURVIVOR);
        let lost_focus = state_during_hold(last, observed).expect("actual focus loss must publish");
        assert!(!lost_focus.focused);
        assert!(lost_focus.visible);
        observed.visible = false;
        observed.minimized = true;
        let hidden =
            state_during_hold(lost_focus, observed).expect("actual visibility must publish");
        assert!(!hidden.visible);
        assert!(hidden.minimized);
        assert_eq!(hidden.display, last.display);
        assert_eq!(hidden.bounds, last.bounds);
        assert_eq!(hidden.content_bounds, last.content_bounds);
        assert_eq!(hidden.placement, last.placement);
        assert_eq!(hidden.scale_factor, last.scale_factor);
        assert!(state_during_hold(hidden, observed).is_none());
    }

    #[test]
    fn a_normal_move_to_another_connected_display_can_publish_its_lifecycle() {
        let screens = displays();
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 560.0, 420.0));
        let moved = at(SURVIVOR, rect(-704.0, 42.0, 560.0, 420.0));

        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(moved, &screens, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert!(tracker.can_publish_without_location(Some(SURVIVOR)));
    }

    #[test]
    fn a_close_control_touching_the_work_area_by_one_point_is_not_reachable() {
        let work = rect(0.0, 0.0, 800.0, 600.0);
        let band = rect(0.0, 0.0, 860.0, 38.0);
        assert!(accessible_drag_band(work, work, rect(799.0, 7.0, 27.0, 27.0), band).is_none());
        assert_eq!(
            accessible_drag_band(work, work, rect(773.0, 7.0, 27.0, 27.0), band),
            Some(rect(0.0, 0.0, 800.0, 38.0))
        );
    }

    #[test]
    fn a_stale_close_control_outside_the_live_client_is_inaccessible() {
        let work = rect(0.0, 0.0, 1000.0, 800.0);
        let client = rect(440.0, 80.0, 400.0, 290.0);
        let title = rect(440.0, 80.0, 550.0, 38.0);
        let stale_close = rect(953.0, 86.0, 27.0, 27.0);
        let fitted_close = rect(803.0, 86.0, 27.0, 27.0);

        assert!(accessible_drag_band(work, client, stale_close, title).is_none());
        assert_eq!(
            accessible_drag_band(work, client, fitted_close, title),
            Some(rect(440.0, 80.0, 400.0, 38.0))
        );
    }

    #[test]
    fn a_drag_band_outside_the_live_client_is_inaccessible() {
        let work = rect(0.0, 0.0, 1000.0, 800.0);
        let client = rect(440.0, 80.0, 400.0, 290.0);
        let close = rect(803.0, 86.0, 27.0, 27.0);
        let stale_title = rect(841.0, 80.0, 100.0, 38.0);

        assert!(accessible_drag_band(work, client, close, stale_title).is_none());
    }

    #[test]
    fn only_the_latest_layout_replays_the_current_move_once() {
        let before = at(PRIMARY, rect(440.0, 80.0, 550.0, 290.0));
        let resized = at(PRIMARY, rect(440.0, 80.0, 400.0, 290.0));
        let mut layout = LayoutReadback::default();
        layout.defer(resized, Some(before));
        layout.begin(1);
        layout.begin(2);
        layout.defer(resized, None);

        assert!(layout.pending());
        assert!(!layout.committed(1));
        assert!(layout.pending());
        assert!(layout.take_ready().is_none());
        assert!(layout.committed(2));
        let report = layout
            .take_ready()
            .expect("latest layout commits the deferred report");
        assert_eq!(report.before_move_if_current(Some(resized)), Some(before));
        assert_eq!(report.before_move_if_current(Some(before)), None);
        assert!(!layout.committed(2));
        assert!(layout.take_ready().is_none());
        assert!(!layout.pending());
    }

    #[test]
    fn layout_ack_during_a_second_drag_preserves_the_first_move_intent() {
        let before = at(DETACHED, rect(880.0, 80.0, 550.0, 290.0));
        let moved = at(SURVIVOR, rect(-740.0, 80.0, 400.0, 290.0));
        let mut layout = LayoutReadback::default();
        layout.begin(1);
        layout.defer(moved, Some(before));

        // The ACK arrives inside the next native move loop. The visible
        // HWND is still at the previous drag's final position.
        let _ = layout.committed(1);
        let second_move_start = moved;
        let second_move_end = moved;
        let second_move = Some(second_move_start).filter(|start| *start != second_move_end);
        let deferred = layout.take_ready();
        let deliberate = second_move
            .or_else(|| {
                deferred.and_then(|report| report.before_move_if_current(Some(second_move_end)))
            })
            .is_some();

        let initial_displays = displays();
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe(before, &initial_displays, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(second_move_end, &initial_displays, deliberate, |_| panic!()),
            Decision::Publish
        );
        let surviving_displays = [initial_displays[0].clone(), initial_displays[2].clone()];
        assert_eq!(
            tracker.observe(second_move_end, &surviving_displays, false, |_| panic!()),
            Decision::Publish,
            "detaching the old display must preserve the first drag's target"
        );
        assert_eq!(tracker.anchor.unwrap().1, moved);
        assert!(
            layout.take_ready().is_none(),
            "move intent is consumed once"
        );
    }

    #[test]
    fn a_new_passive_location_clears_old_move_intent() {
        let before = at(PRIMARY, rect(440.0, 80.0, 550.0, 290.0));
        let resized = at(PRIMARY, rect(440.0, 80.0, 400.0, 290.0));
        let passive = at(PRIMARY, rect(450.0, 80.0, 400.0, 290.0));
        let mut layout = LayoutReadback::default();
        layout.begin(1);
        layout.defer(resized, Some(before));
        layout.defer(passive, None);
        assert!(layout.committed(1));
        let report = layout
            .take_ready()
            .expect("layout commits the latest location");
        assert_eq!(report.before_move_if_current(Some(passive)), None);
        assert!(!layout.pending());
    }

    #[test]
    fn a_layout_with_no_deferred_report_does_not_recheck() {
        let mut layout = LayoutReadback::default();
        layout.begin(1);

        assert!(!layout.committed(1));
        assert!(layout.take_ready().is_none());
        assert!(!layout.pending());
    }

    #[test]
    fn display_removal_keeps_the_original_anchor_in_both_notification_orders() {
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let provisional = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let destination = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));

        for state_first in [true, false] {
            let mut tracker = Tracker::default();
            let before = displays();
            let after = [before[0].clone(), before[2].clone()];
            assert_eq!(
                tracker.observe(original, &before, false, |_| panic!()),
                Decision::Publish
            );
            let observed = if state_first {
                assert_eq!(
                    tracker.observe(provisional, &before, false, |_| panic!()),
                    Decision::Publish
                );
                provisional
            } else {
                original
            };
            assert_eq!(
                tracker.observe(observed, &after, false, |_| panic!()),
                Decision::Fit(destination)
            );
            assert_eq!(tracker.anchor.unwrap().1, original);
            assert_eq!(
                tracker.observe(provisional, &after, false, |_| panic!()),
                Decision::Hold
            );
            assert!(!tracker.confirm_fit(provisional, &after[0], || panic!()));
            assert_eq!(tracker.anchor.unwrap().1, original);

            assert!(tracker.confirm_fit(destination, &after[0], || panic!()));
            assert_eq!(tracker.anchor.unwrap().1, destination);
            assert_eq!(
                tracker.observe(original, &after, false, |_| panic!()),
                Decision::Hold
            );
            assert_eq!(
                tracker.observe(provisional, &after, false, |_| panic!()),
                Decision::Hold
            );
            assert_eq!(
                tracker.observe(destination, &after, false, |_| panic!()),
                Decision::Publish
            );
        }
    }

    #[test]
    fn only_a_confirmed_user_or_app_move_adopts_another_connected_screen() {
        let before = displays();
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 560.0, 420.0));
        let moved = at(SURVIVOR, rect(-704.0, 42.0, 560.0, 420.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(moved, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(
            tracker.observe(moved, &before, true, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, moved);
        let after = [before[0].clone(), before[2].clone()];
        assert_eq!(
            tracker.observe(moved, &after, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, moved);
    }

    #[test]
    fn a_smaller_work_area_moves_only_proven_unreachable_controls() {
        let mut displays = displays();
        let mut tracker = Tracker::default();
        let original = at(PRIMARY, rect(90.0, 95.0, 650.0, 500.0));
        let smaller = rect(0.0, 0.0, 800.0, 510.0);
        let unreachable = rect(0.0, 134.0, 800.0, 376.0);
        let fitted = at(PRIMARY, rect(90.0, 134.0, 650.0, 376.0));

        assert_eq!(
            tracker.observe(original, &displays, false, |_| panic!()),
            Decision::Publish
        );
        displays[0].visible_bounds = smaller;
        assert_eq!(
            tracker.observe(original, &displays, false, |_| Some(true)),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        displays[0].visible_bounds = unreachable;
        assert_eq!(
            tracker.observe(original, &displays, false, |_| None),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(original, &displays, false, |_| Some(false)),
            Decision::Fit(fitted)
        );
        assert!(!tracker.confirm_fit(original, &displays[0], || Some(false)));
        assert!(tracker.confirm_fit(fitted, &displays[0], || panic!()));
        assert_eq!(
            tracker.observe(fitted, &displays, false, |_| panic!()),
            Decision::Publish
        );
    }

    #[test]
    fn a_later_valid_read_confirms_a_fit_without_reissuing_the_native_request() {
        let before = displays();
        let after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let interim = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let requested = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let actually_placed = at(PRIMARY, rect(0.0, 0.0, 799.5, 600.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(requested)
        );
        assert!(!tracker.confirm_fit(interim, &after[0], || panic!()));
        assert!(!tracker.can_publish_without_location(Some(SURVIVOR)));
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(actually_placed, &after, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, actually_placed);
        assert_eq!(tracker.pending, None);
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Hold
        );
    }

    #[test]
    fn a_previous_placement_inside_a_larger_area_is_not_the_new_fit_reply() {
        let before = displays();
        let mut after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let interim = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let first = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let second = at(PRIMARY, rect(0.0, 0.0, 900.0, 700.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(first)
        );
        after[0].visible_bounds = second.bounds;
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(second)
        );
        assert_eq!(
            tracker.observe(first, &after, false, |_| Some(true)),
            Decision::Hold
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert!(!tracker.confirm_fit(first, &after[0], || Some(true)));
        assert_eq!(
            tracker.observe(first, &after, false, |_| Some(true)),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(second, &after, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, second);
    }

    #[test]
    fn a_late_offscreen_title_on_the_same_display_gets_one_fit() {
        let mut screens = displays();
        let mut tracker = Tracker::default();
        let original = at(PRIMARY, rect(0.0, 0.0, 600.0, 400.0));
        let caption_offscreen = at(PRIMARY, rect(0.0, -55.0, 600.0, 400.0));
        let user_moved = at(PRIMARY, rect(70.0, 45.0, 600.0, 400.0));

        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );
        screens[0].visible_bounds = rect(0.0, 0.0, 700.0, 500.0);
        assert_eq!(
            tracker.observe(original, &screens, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(caption_offscreen, &screens, false, |_| None),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(caption_offscreen, &screens, false, |_| Some(false)),
            Decision::Fit(original)
        );
        assert_eq!(
            tracker.observe(caption_offscreen, &screens, false, |_| Some(false)),
            Decision::Hold
        );
        assert!(tracker.confirm_fit(original, &screens[0], || panic!()));
        assert_eq!(
            tracker.observe(caption_offscreen, &screens, false, |_| Some(false)),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(user_moved, &screens, true, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, user_moved);
    }

    #[test]
    fn only_a_hard_failure_and_a_real_position_change_allow_one_retry() {
        let before = displays();
        let after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let interim = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let next = at(SURVIVOR, rect(-776.0, 24.0, 720.0, 560.0));
        let later = at(SURVIVOR, rect(-772.0, 24.0, 720.0, 560.0));
        let requested = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let safe_landing = at(PRIMARY, rect(10.0, 10.0, 750.0, 570.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(requested)
        );
        assert_eq!(
            tracker.observe(next, &after, false, |_| panic!()),
            Decision::Hold
        );
        tracker.fit_rejected(requested, next);
        assert_eq!(
            tracker.observe(next, &after, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(later, &after, false, |_| panic!()),
            Decision::Fit(requested)
        );
        tracker.fit_rejected(requested, later);
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Hold
        );
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(
            tracker.observe(safe_landing, &after, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, safe_landing);
    }

    #[test]
    fn a_real_drag_with_reachable_controls_can_end_a_rejected_fit() {
        let before = displays();
        let after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let interim = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let requested = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let dragged = at(PRIMARY, rect(-20.0, 24.0, 600.0, 420.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(requested)
        );
        tracker.fit_rejected(requested, interim);
        assert_eq!(
            tracker.observe(dragged, &after, true, |_| Some(false)),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(dragged, &after, true, |_| Some(true)),
            Decision::Publish
        );
        assert_eq!(tracker.anchor.unwrap().1, dragged);
        assert_eq!(tracker.pending, None);
    }

    #[test]
    fn a_confirmed_move_can_repair_one_later_unreachable_native_position() {
        let before = displays();
        let after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let interim = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let requested = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let inaccessible = at(PRIMARY, rect(0.0, -55.0, 800.0, 600.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(interim, &after, false, |_| panic!()),
            Decision::Fit(requested)
        );
        assert!(tracker.confirm_fit(requested, &after[0], || panic!()));
        assert_eq!(
            tracker.observe(requested, &after, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(inaccessible, &after, false, |_| Some(false)),
            Decision::Fit(requested)
        );
        assert_eq!(
            tracker.observe(inaccessible, &after, false, |_| Some(false)),
            Decision::Hold
        );
        assert!(tracker.confirm_fit(requested, &after[0], || panic!()));
        assert_eq!(
            tracker.observe(inaccessible, &after, false, |_| Some(false)),
            Decision::Hold
        );
        assert_eq!(
            tracker.observe(requested, &after, false, |_| panic!()),
            Decision::Publish
        );
    }

    #[test]
    fn an_old_fit_ack_does_not_commit_after_a_second_topology_change() {
        let before = displays();
        let mut after = [before[0].clone(), before[2].clone()];
        let mut tracker = Tracker::default();
        let original = at(DETACHED, rect(880.0, 40.0, 1000.0, 850.0));
        let provisional = at(SURVIVOR, rect(-780.0, 24.0, 720.0, 560.0));
        let old_fit = at(PRIMARY, rect(0.0, 0.0, 800.0, 600.0));
        let latest_fit = at(PRIMARY, rect(0.0, 0.0, 800.0, 490.0));

        assert_eq!(
            tracker.observe(original, &before, false, |_| panic!()),
            Decision::Publish
        );
        assert_eq!(
            tracker.observe(provisional, &after, false, |_| panic!()),
            Decision::Fit(old_fit)
        );
        after[0].visible_bounds = latest_fit.bounds;
        assert!(!tracker.confirm_fit(old_fit, &after[0], || panic!()));
        assert_eq!(tracker.anchor.unwrap().1, original);
        assert_eq!(
            tracker.observe(provisional, &after, false, |_| panic!()),
            Decision::Fit(latest_fit)
        );
        assert!(tracker.confirm_fit(latest_fit, &after[0], || panic!()));
        assert_eq!(tracker.anchor.unwrap().1, latest_fit);
    }
}
