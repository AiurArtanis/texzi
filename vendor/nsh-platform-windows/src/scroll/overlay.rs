//! Opt-in overlay paint for the workbench's existing native scroll thumbs.

use std::rc::Rc;

use nsh_core::{Bounds, Color, Point, Points};
use serde_json::Value;

use crate::{
    render::DrawCx,
    surface::{Next, Surface},
    view::{NshView, ViewState},
};
use windows::{
    UI::ViewManagement::UISettings,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

const IDLE_SECONDS: f64 = 0.9;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Appearance {
    always: bool,
    high_contrast: bool,
    iris: [Color; 2],
    ink: [Color; 2],
}

/// Interaction and deadline belong to one mounted native scroll view.
pub(crate) struct Overlay {
    appearance: Appearance,
    hovered: bool,
    over_thumb: bool,
    dragging: bool,
    until: Option<f64>,
}

impl Overlay {
    fn new(appearance: Appearance) -> Self {
        Self {
            appearance,
            hovered: false,
            over_thumb: false,
            dragging: false,
            until: None,
        }
    }

    pub(super) fn shown(&self) -> bool {
        self.appearance.always || self.hovered || self.dragging || self.until.is_some()
    }

    fn width(&self) -> f32 {
        if self.dragging || self.appearance.always {
            8.0
        } else if self.over_thumb {
            6.0
        } else {
            4.0
        }
    }

    fn color(&self, dark: bool) -> Color {
        let theme = usize::from(dark);
        if self.appearance.high_contrast {
            self.appearance.ink[theme]
        } else if self.dragging {
            self.appearance.iris[theme]
        } else if self.appearance.always {
            self.appearance.ink[theme]
        } else {
            Color(match (dark, self.over_thumb) {
                (false, false) => 0x181b2547,
                (false, true) => 0x181b2570,
                (true, false) => 0xe9edf64d,
                (true, true) => 0xe9edf67a,
            })
        }
    }

    fn activity(&mut self, now: f64) -> bool {
        !self.appearance.always && self.until.replace(now + IDLE_SECONDS).is_none()
    }

    fn expire(&mut self, now: f64) -> Next {
        match self.until {
            Some(until) if until > now => Next::At(until),
            _ => {
                self.until = None;
                Next::Done
            }
        }
    }
}

/// The app sends the current palette and accessibility choice to the mounted scroller.
pub(crate) fn configure(view: &NshView, args: &Value) {
    let color = |index: usize| Some(Color(u32::try_from(args[index].as_u64()?).ok()?));
    let (
        Some(always),
        Some(high_contrast),
        Some(light_iris),
        Some(dark_iris),
        Some(light_ink),
        Some(dark_ink),
    ) = (
        args[0].as_bool(),
        args[1].as_bool(),
        color(2),
        color(3),
        color(4),
        color(5),
    )
    else {
        return;
    };
    let appearance = Appearance {
        always: always || high_contrast,
        high_contrast,
        iris: [light_iris, dark_iris],
        ink: [light_ink, dark_ink],
    };
    {
        let mut view = view.state_mut();
        match &mut view.overlay_scrollbar {
            Some(overlay) if overlay.appearance == appearance => return,
            Some(overlay) => overlay.appearance = appearance,
            None => view.overlay_scrollbar = Some(Overlay::new(appearance)),
        }
    }
    view.changed();
}

pub(super) fn activity(surface: &Rc<Surface>, view: &NshView) {
    let new_deadline = view
        .state_mut()
        .overlay_scrollbar
        .as_mut()
        .is_some_and(|overlay| overlay.activity(surface.clock()));
    if new_deadline {
        let view = view.clone();
        surface.on_frame(move |_, now| {
            if !view.attached() {
                if let Some(overlay) = &mut view.state_mut().overlay_scrollbar {
                    overlay.until = None;
                    overlay.hovered = false;
                    overlay.over_thumb = false;
                    overlay.dragging = false;
                }
                return Next::Done;
            }
            let next = view
                .state_mut()
                .overlay_scrollbar
                .as_mut()
                .map_or(Next::Done, |overlay| overlay.expire(now));
            if matches!(next, Next::Done) {
                view.changed();
            }
            next
        });
    }
}

pub(crate) fn hover(view: &NshView, position: Option<Point<Points>>) {
    let visible = view.visible_bounds();
    let changed = {
        let mut state = view.state_mut();
        let over_thumb = position.is_some_and(|at| {
            state
                .scroll
                .as_ref()
                .is_some_and(|scroll| scroll.grabs_thumb_within(state.frame.size, visible, at))
        });
        let Some(overlay) = &mut state.overlay_scrollbar else {
            return;
        };
        let hovered = position.is_some();
        let changed = (hovered, over_thumb) != (overlay.hovered, overlay.over_thumb);
        overlay.hovered = hovered;
        overlay.over_thumb = over_thumb;
        changed
    };
    if changed {
        view.changed();
    }
}

pub(super) fn dragging(view: &NshView, dragging: bool) {
    let changed = view
        .state_mut()
        .overlay_scrollbar
        .as_mut()
        .is_some_and(|overlay| std::mem::replace(&mut overlay.dragging, dragging) != dragging);
    if changed {
        view.changed();
    }
}

/// Only the cross-axis paint changes. The native thumb's anchored edge,
/// length and travel remain the ones used by the captured gesture.
fn across(mut rect: Bounds<Points>, horizontal: bool, width: f32) -> Bounds<Points> {
    let width = Points(width);
    if horizontal {
        rect.origin.y = rect.origin.y + rect.size.height - width;
        rect.size.height = width;
    } else {
        rect.origin.x = rect.origin.x + rect.size.width - width;
        rect.size.width = width;
    }
    rect
}

pub(super) fn draw(cx: &DrawCx<'_>, state: &ViewState, rect: Bounds<Points>, horizontal: bool) {
    let Some(overlay) = &state.overlay_scrollbar else {
        return;
    };
    if !overlay.shown() {
        return;
    }
    let width = overlay.width();
    let rect = across(rect, horizontal, width);
    super::fill_rounded(
        cx,
        rect.origin.x.0,
        rect.origin.y.0,
        rect.size.width.0,
        rect.size.height.0,
        width / 2.0,
        overlay.color(cx.dark),
    );
}

/// Windows 10 1903 and newer expose the system's auto-hide preference here.
/// Query on a blocking worker and balance even an already initialized apartment.
pub fn auto_hide_scrollbars() -> Option<bool> {
    // SAFETY: this worker uses and releases the WinRT objects on the same thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let preference = UISettings::new()
        .and_then(|settings| settings.AutoHideScrollBars())
        .ok();
    // SAFETY: pairs the successful initialization, after the settings object was released.
    unsafe { RoUninitialize() };
    preference
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::geometry::{bounds, point, px, size};

    use crate::input::{PointerEvent, PointerKind, pointer};
    use nsh_core::{MountItem, ROOT_ID, ViewKind};

    fn viewport(height: f32) -> (Rc<Surface>, NshView) {
        let surface = Surface::new(Default::default());
        surface.without_shader_renderer();
        let frame = bounds(point(px(0.0), px(0.0)), size(px(300.0), px(400.0)));
        surface.root.state_mut().frame = frame;
        let apply = |item: MountItem| surface.mounter.borrow_mut().apply(&surface, &item);
        apply(MountItem::Create {
            id: 2,
            kind: ViewKind::Scroll,
        });
        apply(MountItem::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        });
        let view = surface.view(2).unwrap();
        {
            let mut state = view.state_mut();
            state.frame = frame;
            let scroll = state.scroll.as_mut().unwrap();
            scroll.content = size(px(300.0), px(height));
            scroll.indicator = true;
        }
        configure(&view, &serde_json::json!([false, false, 1, 2, 3, 4]));
        (surface, view)
    }

    fn mouse(surface: &Rc<Surface>, kind: PointerKind, x: f32, y: f32, buttons: u8, time: f64) {
        pointer(
            surface,
            PointerEvent {
                kind,
                x,
                y,
                button: 0,
                buttons,
                pointer: 1,
                touch: false,
                pen: false,
                time,
                clicks: 1,
                modifiers: Default::default(),
            },
        );
    }

    #[test]
    fn mouse_release_uses_the_final_thumb_for_overlay_hover() {
        for (release_x, expected_width) in [(100.0, 4.0), (295.0, 6.0)] {
            let (surface, view) = viewport(800.0);
            let width = || view.state().overlay_scrollbar.as_ref().unwrap().width();
            mouse(&surface, PointerKind::Move, 295.0, 100.0, 0, 0.0);
            assert_eq!(width(), 6.0);
            assert!(!crate::scroll::grabs_thumb(&view, 295.0, 300.0));
            mouse(&surface, PointerKind::Down, 295.0, 100.0, 1, 0.01);
            mouse(&surface, PointerKind::Move, 295.0, 300.0, 1, 0.02);
            assert_eq!(width(), 8.0);
            mouse(&surface, PointerKind::Up, release_x, 300.0, 0, 0.03);
            assert!(crate::scroll::grabs_thumb(&view, 295.0, 300.0));
            assert!(!crate::scroll::grabs_thumb(&view, 295.0, 100.0));
            assert_eq!(width(), expected_width, "release at x={release_x}");
        }
    }

    #[test]
    fn a_late_rich_thumb_position_uses_the_current_mouse_for_hover() {
        use nsh_core::EventPayload;
        for leave in [true, false] {
            let (surface, view) = viewport(10_000.0);
            surface.record_events();
            let marker = NshView::new(3, ViewKind::View);
            marker.state_mut().props.test_id = Some("texzi.rich.thumb-target".into());
            marker.insert_before(&view, None);
            let width = || view.state().overlay_scrollbar.as_ref().unwrap().width();
            mouse(&surface, PointerKind::Move, 295.0, 18.0, 0, 0.0);
            assert_eq!(width(), 6.0);
            mouse(&surface, PointerKind::Down, 295.0, 18.0, 1, 0.01);
            mouse(&surface, PointerKind::Move, 295.0, 200.0, 1, 0.02);
            assert_eq!(width(), 8.0);
            mouse(&surface, PointerKind::Up, 295.0, 200.0, 0, 0.03);
            let gesture = surface
                .take_events()
                .into_iter()
                .find_map(|(id, _, event)| match event {
                    EventPayload::Native { name, data } if id == 3 && &*name == "thumbBegin" => {
                        data[0].as_u64()
                    }
                    _ => None,
                })
                .expect("virtual thumb captured");
            assert_eq!(view.state().scroll.as_ref().unwrap().y.0, 0.0);
            assert_eq!(width(), 4.0);
            if leave {
                mouse(&surface, PointerKind::Leave, 295.0, 200.0, 0, 0.04);
            }
            crate::scroll::rich_thumb::command(
                &surface,
                &view,
                "texziApplyRichThumb",
                &serde_json::json!([3, gesture, 1, 0.5]),
            );
            assert_eq!(view.state().scroll.as_ref().unwrap().y.0, 4800.0);
            assert!(crate::scroll::grabs_thumb(&view, 295.0, 200.0));
            assert_eq!(width(), if leave { 4.0 } else { 6.0 }, "leave={leave}");
        }
    }

    fn appearance(always: bool, high_contrast: bool) -> Appearance {
        Appearance {
            always,
            high_contrast,
            iris: [Color(0x5b50e6ff), Color(0x9b92ffff)],
            ink: [Color(0x181b25ff), Color(0xe9edf6ff)],
        }
    }

    #[test]
    fn idle_and_hover_deadlines_do_not_cross_viewports() {
        let mut document = Overlay::new(appearance(false, false));
        let mut outline = Overlay::new(appearance(false, false));
        assert!(!document.shown());
        assert!(document.activity(0.0));
        assert!(outline.activity(0.2));
        assert!(!document.activity(0.35), "activity moves the same deadline");
        assert!(matches!(document.expire(1.1), Next::At(until) if until == 1.25));
        assert!(matches!(outline.expire(1.1), Next::Done));
        assert!(document.shown());
        assert!(!outline.shown());
        assert!(matches!(document.expire(1.25), Next::Done));
        assert!(!document.shown());

        document.hovered = true;
        assert_eq!(document.width(), 4.0);
        assert!(document.shown());
        document.over_thumb = true;
        assert_eq!(document.width(), 6.0);
        document.dragging = true;
        document.hovered = false;
        assert_eq!(document.width(), 8.0);
        assert_eq!(document.color(true), Color(0x9b92ffff));
        assert!(document.shown());
        document.dragging = false;
        assert!(!document.shown());
    }

    #[test]
    fn accessible_thumb_is_opaque_and_widening_keeps_the_native_travel() {
        for high_contrast in [false, true] {
            let mut overlay = Overlay::new(appearance(true, high_contrast));
            assert!(overlay.shown());
            assert_eq!(overlay.width(), 8.0);
            assert_eq!(overlay.color(false), Color(0x181b25ff));
            overlay.dragging = true;
            assert_eq!(
                overlay.color(false),
                Color(if high_contrast {
                    0x181b25ff
                } else {
                    0x5b50e6ff
                })
            );
        }
        let vertical = bounds(point(px(95.0), px(14.0)), size(px(3.0), px(60.0)));
        let horizontal = bounds(point(px(14.0), px(95.0)), size(px(60.0), px(3.0)));
        for width in [4.0, 6.0, 8.0] {
            let adjusted = across(vertical, false, width);
            assert_eq!(adjusted.origin.y, vertical.origin.y);
            assert_eq!(adjusted.size.height, vertical.size.height);
            assert_eq!(adjusted.origin.x + adjusted.size.width, px(98.0));
            assert_eq!(adjusted.size.width, px(width));
            let adjusted = across(horizontal, true, width);
            assert_eq!(adjusted.origin.x, horizontal.origin.x);
            assert_eq!(adjusted.size.width, horizontal.size.width);
            assert_eq!(adjusted.origin.y + adjusted.size.height, px(98.0));
            assert_eq!(adjusted.size.height, px(width));
        }
    }
}
