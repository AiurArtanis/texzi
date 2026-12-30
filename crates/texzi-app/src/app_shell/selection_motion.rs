//! The one indicator that marks the selected row of a list and moves to the
//! next one. The rows show the selection themselves, at once; this only
//! follows, takes no input and leaves text, icons, scrolling and focus alone.
use super::*;
use nsh_core::element::{after_render, reduce_motion, untracked};
use std::collections::{BTreeMap, HashMap};

mod spring;
#[cfg(test)]
pub(super) mod tests;

use spring::Motion;
pub(super) use spring::{Approach, Target};

/// A frame later than this is a stall, not a long step.
const FRAME_MAX: f32 = 64.0;
/// The real time one selection may take to arrive, stalls included.
const DEADLINE: std::time::Duration = std::time::Duration::from_millis(spring::TRAVEL_MAX as u64);

#[derive(Clone, Copy)]
pub(super) struct Indicator {
    motion: Stored<Motion>,
    at: AnimatedValue,
    opacity: AnimatedValue,
    size: Signal<f32>,
    /// Whether the frame loop runs. The loop belongs to `owner`, so it ends
    /// with the list and not with the row or effect that set it going.
    running: Stored<bool>,
    /// When the present selection was made, on the monotonic clock. A new
    /// layout of the same row does not renew it.
    since: Stored<nsh_core::time::Instant>,
    owner: Owner,
}

impl Indicator {
    pub(super) fn new() -> Self {
        Self {
            motion: stored(Motion::default()),
            at: animated_value(0.0),
            opacity: animated_value(0.0),
            size: signal(0.0),
            running: stored(false),
            since: stored(nsh_core::time::now()),
            owner: Owner::current(),
        }
    }

    pub(super) fn placed(self) -> bool {
        self.motion.with(|motion| motion.placed())
    }

    pub(super) fn moving(self) -> bool {
        self.motion.with(|motion| motion.moving())
    }

    pub(super) fn hide(self) {
        self.motion.with(Motion::hide);
        self.show();
    }

    /// Heads for `target`, a new selection, from where the indicator is now.
    pub(super) fn aim(self, target: Target, approach: Approach) {
        self.since.replace(nsh_core::time::now());
        self.head(target, approach);
    }

    /// Heads for `target` without giving the selection more time.
    fn head(self, target: Target, approach: Approach) {
        let reduced = untracked(reduce_motion);
        self.motion
            .with(|motion| motion.aim(target, approach, reduced));
        self.show();
        if !self.moving() || self.running.replace(true) {
            return;
        }
        let mut last = nsh_core::time::now();
        self.owner.run(|| {
            spawn(async move {
                loop {
                    let frame = next_frame().await;
                    let dt = frame.saturating_duration_since(last).as_secs_f32() * 1000.0;
                    last = last.max(frame);
                    // The step below is capped, so it cannot count the time
                    // of a stall. The clock can.
                    let late = frame.saturating_duration_since(self.since.get()) >= DEADLINE;
                    let more = self.motion.with(|motion| {
                        // Reduced motion can come on during a trip.
                        if late || reduce_motion() {
                            motion.finish();
                        }
                        motion.step(dt.min(FRAME_MAX))
                    });
                    self.show();
                    if !more {
                        self.running.replace(false);
                        return;
                    }
                }
            });
        });
    }

    /// Like [`Self::aim`] for a row that carries the indicator itself, in its
    /// own coordinates: `by` is how far the last place was from the new one.
    pub(super) fn aim_from(self, by: f32, target: Target) {
        self.motion.with(|motion| motion.rebase(by));
        self.aim(target, Approach::Spring);
    }

    fn show(self) {
        let (at, opacity, size) = self
            .motion
            .with(|motion| (motion.at, motion.opacity, motion.size));
        self.at.set(at);
        self.opacity.set(opacity);
        if (self.size.get_untracked() - size).abs() > 0.01 {
            self.size.set(size);
        }
    }

    /// Follows `target`, the selected row's key and geometry. `None` is no
    /// selection; a row without geometry has not been laid out yet.
    /// `viewport` is the visible stretch of the list, where it scrolls.
    pub(super) fn follow<K: Clone + PartialEq + 'static>(
        self,
        target: Memo<Option<(K, Option<Target>)>>,
        viewport: impl Fn() -> Option<(f32, f32)> + 'static,
    ) {
        self.follow_from(stored(None), target, viewport);
    }

    /// [`Self::follow`] for rows that are made again under the indicator:
    /// `previous` keeps the selected key from one set of rows to the next.
    pub(super) fn follow_from<K: Clone + PartialEq + 'static>(
        self,
        previous: Stored<Option<K>>,
        target: Memo<Option<(K, Option<Target>)>>,
        viewport: impl Fn() -> Option<(f32, f32)> + 'static,
    ) {
        effect(move || match target.get() {
            None => {
                // One row can go before the next one takes over in the same
                // update. Keep the origin until the update has settled.
                after_render(move || {
                    if target.try_get() == Some(None) {
                        previous.replace(None);
                        self.hide();
                    }
                });
            }
            Some((_, None)) => {}
            Some((key, Some(place))) => {
                let moved = previous.replace(Some(key.clone())) != Some(key);
                if moved {
                    self.aim(place, self.origin(untracked(&viewport)));
                } else if self.moving() {
                    // The row was laid out again during the trip.
                    self.head(place, Approach::Spring);
                } else {
                    self.head(place, Approach::Direct);
                }
            }
        });
    }

    /// Comes in from the nearer edge if the last place is out of view.
    fn origin(self, viewport: Option<(f32, f32)>) -> Approach {
        let (placed, at, size) = self
            .motion
            .with(|motion| (motion.placed(), motion.at, motion.size));
        match viewport {
            Some((start, end)) if placed && end > start => {
                if at + size < start {
                    Approach::Edge(start - size)
                } else if at > end {
                    Approach::Edge(end)
                } else {
                    Approach::Spring
                }
            }
            _ => Approach::Spring,
        }
    }

    /// The moving part of a vertical list. It lies in the list's content,
    /// from the content's top.
    pub(super) fn vertical(self, view: View) -> View {
        self.overlay(view)
            .top(px(0.0))
            .h(move || px(self.size.get()))
            .bind_translate_y(&self.at)
    }

    /// The moving part of a horizontal list, from the content's left.
    pub(super) fn horizontal(self, view: View) -> View {
        self.overlay(view)
            .left(px(0.0))
            .w(move || px(self.size.get()))
            .bind_translate_x(&self.at)
    }

    fn overlay(self, view: View) -> View {
        view.absolute()
            .accessible(false)
            .pointer_events(PointerEvents::None)
            .bind_opacity(&self.opacity)
    }
}

/// The indicator of a list that mounts only some of its rows and does not
/// say where the others are. The selected row carries the bar; when it
/// changes, the bar starts as far away as the last row is.
#[derive(Clone, Copy)]
pub(super) struct Carried {
    indicator: Indicator,
    rows: Stored<HashMap<SharedString, ElementRef>>,
    /// Counts selections and lists. A measurement answers later and only
    /// counts for the number it was asked under: the same row can be selected
    /// again in between, or come back in another list.
    turn: Stored<u64>,
    /// The selection that waits for its measurement.
    waiting: Stored<Option<(SharedString, Target)>>,
    carrier: Signal<Option<SharedString>>,
}

impl Carried {
    pub(super) fn new() -> Self {
        Self {
            indicator: Indicator::new(),
            rows: stored(HashMap::new()),
            turn: stored(0),
            waiting: stored(None),
            carrier: signal(None),
        }
    }

    fn next_turn(self) -> u64 {
        self.waiting.replace(None);
        let turn = self.turn.get().wrapping_add(1);
        self.turn.replace(turn);
        turn
    }

    /// The rows are those of another list. A selection still waiting to be
    /// measured is put in place: it has no way to go between two lists.
    pub(super) fn relist(self) {
        let waiting = self.waiting.get();
        self.next_turn();
        if let Some((id, target)) = waiting {
            self.carrier.set(Some(id));
            self.indicator.aim(target, Approach::Direct);
        }
    }

    /// The list selected `id`. `direct` places the bar without a trip.
    pub(super) fn select(self, id: Option<SharedString>, direct: bool, target: Target) {
        let turn = self.next_turn();
        let direct = direct || untracked(reduce_motion);
        let row = move |id: &SharedString| self.rows.with(|rows| rows.get(id).copied());
        let last = self.carrier.get_untracked();
        let Some(id) = id else {
            self.carrier.set(None);
            return self.indicator.hide();
        };
        let Some(last) = last.filter(|_| !direct) else {
            self.carrier.set(Some(id));
            return self.indicator.aim(target, Approach::Direct);
        };
        let place = move |id: SharedString, by: Option<f32>| {
            self.carrier.set(Some(id));
            match by {
                Some(by) => self.indicator.aim_from(by, target),
                None => {
                    // One of the rows is not there to measure.
                    self.indicator.hide();
                    self.indicator.aim(target, Approach::Spring);
                }
            }
        };
        let Some((from, to)) = row(&last).zip(row(&id)) else {
            return place(id, None);
        };
        self.waiting.replace(Some((id.clone(), target)));
        self.indicator.owner.run(|| {
            spawn(async move {
                let (start, end) = (from.measure(), to.measure());
                let (start, end) = (start.await, end.await);
                if self.turn.get() != turn {
                    return;
                }
                self.waiting.replace(None);
                // A row made again meanwhile is another element elsewhere.
                let same = row(&last) == Some(from) && row(&id) == Some(to);
                let by = start
                    .zip(end)
                    .filter(|_| same)
                    .map(|(start, end)| start.page.y.0 - end.page.y.0);
                place(id, by);
            });
        });
    }

    /// Adds the bar to `row`, the content of the list's row `id`.
    pub(super) fn row(self, id: SharedString, row: View, bar: impl Fn() -> View + 'static) -> View {
        let here = element_ref();
        self.rows.with(|rows| rows.insert(id.clone(), here));
        cleanup({
            let id = id.clone();
            move || {
                self.rows.try_with(|rows| {
                    if rows.get(&id) == Some(&here) {
                        rows.remove(&id);
                    }
                });
            }
        });
        row.relative().element_ref(&here).child(when(
            move || self.carrier.with(|carrier| carrier.as_ref() == Some(&id)),
            move || self.indicator.vertical(bar()),
        ))
    }
}

/// The bar at the leading edge of a selected row.
pub(super) fn edge_bar() -> View {
    crate::origami::ribbon(view().left(px(0.0)).w(px(3.0)).rounded_full())
}

/// A bar over `size` DIP from `at` leaves this much of the row free at
/// both ends.
pub(super) fn inset(at: f32, size: f32, by: f32) -> (f32, f32) {
    (at + by, (size - 2.0 * by).max(0.0))
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Tab {
    Row(tab_actions::Row),
    Viewer,
}

/// Where the open tabs lie in their strip or bookshelf, as laid out.
#[derive(Clone, Copy)]
pub(super) struct Tabs {
    frames: Signal<BTreeMap<Tab, (f32, f32)>>,
}

impl Tabs {
    pub(super) fn new() -> Self {
        Self {
            frames: signal(BTreeMap::new()),
        }
    }

    pub(super) fn report(self, tab: Tab, at: f32, size: f32) {
        let frame = Some((at, size));
        if self
            .frames
            .with_untracked(|frames| frames.get(&tab).copied())
            != frame
        {
            self.frames.update(|frames| {
                frames.insert(tab, (at, size));
            });
        }
    }

    pub(super) fn forget(self, tab: Tab) {
        if self.frames.try_get().is_none() {
            return; // The whole list went.
        }
        self.frames.update(|frames| {
            frames.remove(&tab);
        });
    }

    /// The indicator of the tab `shell` shows, `margin` in from its ends.
    pub(super) fn indicator(
        self,
        shell: &Rc<Shell>,
        margin: f32,
        viewport: impl Fn() -> Option<(f32, f32)> + 'static,
    ) -> Indicator {
        let shell = shell.clone();
        let target = computed(move || {
            let tab = if shell.settings_active() {
                Tab::Row(tab_actions::Row::Settings)
            } else if shell.viewer.active.get() {
                Tab::Viewer
            } else if let Some(id) = shell.results.active.get() {
                Tab::Row(tab_actions::Row::Results(id))
            } else {
                let id = shell.active.get();
                if !shell.docs.with(|docs| docs.iter().any(|doc| doc.id == id)) {
                    return None;
                }
                Tab::Row(tab_actions::Row::Document(id))
            };
            let frame = self.frames.with(|frames| frames.get(&tab).copied());
            Some((
                tab,
                frame.filter(|&(_, size)| size > 0.0).map(|(at, size)| {
                    let (at, length) = inset(at, size, margin);
                    Target::new(at, length, size)
                }),
            ))
        });
        let indicator = Indicator::new();
        indicator.follow(target, viewport);
        indicator
    }
}
