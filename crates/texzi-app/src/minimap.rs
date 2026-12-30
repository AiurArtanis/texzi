use super::{frame, secondary_foreground, selected_surface, selection_motion};
use crate::editor_owner::NativeView;
use nsh_core::{AccessibilityRole, PointerEvents, PressEvent, element::next_frame, prelude::*};
use std::rc::Rc;
use texzi_document::Body;

const MAX_BANDS: usize = 80;
const MAX_PREFIX: usize = 72;
const MARKER_MIN: f32 = 3.0;

#[derive(Clone, PartialEq)]
struct Miniature {
    lines: usize,
    bands: Vec<(u8, u8)>,
    blocks: Vec<(usize, u8, u8)>,
}

fn sample(body: &Body, code_blocks: bool) -> Miniature {
    let mut blocks = Vec::new();
    let lines = body.logical_line_count();
    let count = lines.min(MAX_BANDS);
    let bands = (0..count)
        .map(|band| {
            let line = band * lines / count;
            let range = body.logical_line_bytes(line).unwrap();
            let prefix = body.source().byte_slice(range);
            let mut start = None;
            let mut indentation = 0;
            let mut non_space_end = 0;
            let mut seen_text = false;
            for (index, ch) in prefix.chars().take(MAX_PREFIX).enumerate() {
                if ch == '\n' {
                    break;
                }
                if !ch.is_whitespace() {
                    if code_blocks {
                        start.get_or_insert(index);
                    }
                    seen_text = true;
                    non_space_end = index + 1;
                } else {
                    if !seen_text {
                        indentation += 1;
                    }
                    if let Some(first) = start.take() {
                        blocks.push((band, first as u8, (index - first) as u8));
                    }
                }
            }
            if let Some(first) = start {
                blocks.push((band, first as u8, (non_space_end - first) as u8));
            }
            (
                indentation as u8,
                non_space_end.saturating_sub(indentation) as u8,
            )
        })
        .collect();
    Miniature {
        lines,
        bands,
        blocks,
    }
}

pub(super) fn render(
    source: Rc<NativeView>,
    viewport: Signal<(u32, u32)>,
    code_blocks: impl Fn() -> bool + 'static,
    navigate: impl Fn(u32) + 'static,
) -> impl IntoElement {
    let code_blocks = computed(code_blocks);
    let image = computed(move || {
        source
            .current_body()
            .map(|body| sample(&body, code_blocks.get()))
    });
    let line_count =
        computed(move || image.with(|picture| picture.as_ref().map_or(0, |p| p.lines)));
    let extent = computed(move || {
        let lines = line_count.get();
        if lines == 0 {
            return (0.0, 0.0);
        }
        let (first, last) = viewport.get();
        let first = (first as usize).min(lines.saturating_sub(1));
        let last = (last as usize + 1).clamp(first + 1, lines);
        (
            first as f32 / lines as f32,
            (last - first) as f32 / lines as f32,
        )
    });
    // The jump that waits for the editor's answer: its number and its line.
    // The first new viewport takes it, whether it is the answer or not.
    let jump = stored(None::<(u64, u32)>);
    let jumps = stored(0_u64);
    let owner = Owner::current();
    let target = Rc::new(move |line| {
        let number = jumps.get().wrapping_add(1);
        jumps.replace(number);
        jump.replace(Some((number, line)));
        navigate(line);
        // The editor scrolls and reports within this update. A jump to a line
        // already in view has no answer, and must not wait for a later scroll.
        owner.run(|| {
            let frame = next_frame();
            spawn(async move {
                let _ = frame.await;
                jump.try_with(|jump| {
                    if jump.is_some_and(|(waiting, _)| waiting == number) {
                        *jump = None;
                    }
                });
            });
        });
    });
    let pointer = target.clone();
    let focused = signal(false);
    let height = signal(0.0_f32);
    let marker = selection_motion::Indicator::new();
    effect(move || {
        let height = height.get();
        let (top, share) = extent.get();
        if height <= 0.0 || share <= 0.0 {
            return marker.hide();
        }
        let size = (share * height).max(MARKER_MIN).min(height);
        let last = height - size;
        let place = selection_motion::Target {
            range: (0.0, last),
            ..selection_motion::Target::new((top * height).min(last), size, size)
        };
        // Scrolling and dragging the editor are followed at once. Only a
        // jump made here has a way to go, and it never swings past its end.
        let (first, last) = viewport.get_untracked();
        let answered = jump
            .replace(None)
            .is_some_and(|(_, line)| (first..=last).contains(&line));
        marker.aim(
            place,
            if answered && marker.placed() {
                selection_motion::Approach::Damped
            } else {
                selection_motion::Approach::Direct
            },
        );
    });
    effect(move || {
        if !focused.get() {
            return;
        }
        for key in ["up", "down", "pageup", "pagedown", "home", "end"] {
            let target = target.clone();
            on_key(key, move |_| {
                let (first, last) = viewport.get_untracked();
                let count = line_count.get_untracked() as u32;
                if count == 0 {
                    return;
                }
                let page = last.saturating_sub(first).max(1);
                let line = match key {
                    "up" => first.saturating_sub(1),
                    "down" => last.saturating_add(1),
                    "pageup" => first.saturating_sub(page),
                    "pagedown" => last.saturating_add(page),
                    "home" => 0,
                    _ => count - 1,
                };
                target(line.min(count - 1));
            });
        }
    });
    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(frame)
        .role(AccessibilityRole::Group)
        .label(crate::i18n::text("minimap.minimapScrollPosition"))
        .focusable(true)
        .app_class("focus-visible:outline-2 focus-visible:outline-ring")
        .on_focus(move |_: &()| focused.set(true))
        .on_blur(move |_: &()| focused.set(false))
        .on_layout(move |bounds: &Bounds<Points>| height.set(bounds.size.height.0))
        .on_press(move |event: &PressEvent| {
            let count = line_count.get_untracked();
            let height = height.get_untracked();
            if count > 0 && height > 0.0 {
                let fraction = (event.position.y.0 / height).clamp(0.0, 1.0);
                pointer(((fraction * count as f32) as usize).min(count - 1) as u32);
            }
        })
        .child(
            marker.vertical(
                view()
                    .test_id("texzi.editor.minimap.viewport")
                    .left_0()
                    .right_0()
                    .bg(selected_surface),
            ),
        )
        // One paint list even for alternating spaces and symbols. Scrolling
        // moves the viewport marker without sampling or rebuilding this layer.
        .child(
            canvas(move || {
                let mut painter = Painter::new();
                let h = height.get();
                let muted = secondary_foreground();
                let accent = super::indicator();
                let blocks = code_blocks.get();
                image.with(|image| {
                    let Some(image) = image else { return painter };
                    let step = h / image.bands.len().max(1) as f32;
                    if blocks {
                        for &(row, x, w) in &image.blocks {
                            painter = painter
                                .fill_color(if x < 8 { accent } else { muted })
                                .fill_rect(
                                    px(4.0 + f32::from(x) * 0.75),
                                    px(row as f32 * step),
                                    px(f32::from(w) * 0.75),
                                    px((step * 0.68).clamp(1.0, 3.0)),
                                );
                        }
                    } else {
                        painter = painter.fill_color(muted);
                        for (row, &(x, w)) in image.bands.iter().enumerate() {
                            painter = painter.fill_rect(
                                px(4.0 + f32::from(x) * 0.75),
                                px(row as f32 * step),
                                px(f32::from(w) * 0.75),
                                px(1.5),
                            );
                        }
                    }
                    painter
                })
            })
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .accessible(false)
            .opacity(move || {
                if code_blocks.get() {
                    0.67_f32
                } else {
                    0.48_f32
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::editor::{Editor, EditorApi, EditorRange};
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, Size,
        element::{JsEvent, Root},
        geometry::point,
        keymap::{Keymap, Keystroke},
    };
    use std::{cell::Cell, sync::Arc};

    #[test]
    fn sample_preserves_indentation_and_uses_only_bounded_line_prefixes() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let repeated = " xyz\n".repeat(3_000);
        let source = NativeView::fixture(&format!("    fn main() {{\u{2028}}}\n{repeated}"));
        let image = sample(&source.current_body().unwrap(), false);
        assert_eq!(image.lines, 3002);
        assert_eq!(image.bands.len(), MAX_BANDS);
        assert_eq!(image.bands[0].0, 4);
        assert_eq!(image.bands[1], (1, 3));

        let single = NativeView::fixture(&"x".repeat(5_000));
        let image = sample(&single.current_body().unwrap(), false);
        assert_eq!(image.bands, vec![(0, MAX_PREFIX as u8)]);
    }

    #[test]
    fn blocks_keep_internal_gaps_and_bound_sampling_by_lines_and_columns() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let source = NativeView::fixture("  let a = 42;\n\n    代码");
        let body = source.current_body().unwrap();
        let map = sample(&body, true);
        assert_eq!(
            map.blocks,
            [(0, 2, 3), (0, 6, 1), (0, 8, 1), (0, 10, 3), (2, 4, 2)]
        );
        assert!(sample(&body, false).blocks.is_empty());
        let many = NativeView::fixture(&format!("{}\n", "x ".repeat(300)).repeat(300));
        let map = sample(&many.current_body().unwrap(), true);
        assert_eq!(map.blocks.len(), MAX_BANDS * MAX_PREFIX / 2);
    }

    type Marker = (Signal<(u32, u32)>, Rc<dyn Fn(u32)>);
    thread_local! {
        static MARKER: std::cell::RefCell<Option<Marker>> = const { std::cell::RefCell::new(None) };
    }

    #[component]
    fn MarkerFixture() -> impl IntoElement {
        let source = NativeView::fixture(&"line\n".repeat(199));
        let viewport = signal((0, 39));
        // The editor answers a jump with the lines it shows then.
        let navigate: Rc<dyn Fn(u32)> =
            Rc::new(move |line| viewport.set((line.min(160), line.min(160) + 39)));
        MARKER.set(Some((viewport, navigate.clone())));
        view().w(px(64.0)).h(px(400.0)).child(render(
            source,
            viewport,
            || false,
            move |line| navigate(line),
        ))
    }

    #[test]
    fn the_viewport_marker_glides_only_for_jumps_and_never_overshoots() {
        use super::super::selection_motion::tests::Mounted;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        for reduced in [false, true] {
            let mut m = Mounted::new(
                &Root::new::<MarkerFixture>(|| ()),
                &clock,
                reduced,
                "texzi.editor.minimap.viewport",
            );
            let (viewport, _) = MARKER.take().unwrap();
            m.frame(16);
            assert_eq!(m.bar(), (0.0, 1.0));
            // The editor scrolls: 200 lines over 400 DIP, at once.
            m.act(move || viewport.set((50, 89)));
            assert_eq!(m.bar(), (100.0, 1.0));
            let map = *m
                .labels
                .iter()
                .find(|(_, label)| *label == crate::i18n::text("minimap.minimapScrollPosition"))
                .unwrap()
                .0;
            let press = EventPayload::Press(PressEvent {
                position: point(px(10.0), px(300.0)),
                ..Default::default()
            });
            assert!(m.core.component_event(map, EventKind::Press, &press));
            let mut last = 100.0;
            for _ in 0..30 {
                m.frame(16);
                let at = m.bar().0;
                assert!(at >= last && at <= 300.0, "{last} to {at}");
                assert!(!reduced || at == 300.0);
                last = at;
            }
            assert_eq!(last, 300.0);
            // Scrolling after the jump is direct again.
            m.act(move || viewport.set((20, 59)));
            assert_eq!(m.bar(), (40.0, 1.0));

            // So is scrolling that starts during the trip.
            assert!(m.core.component_event(map, EventKind::Press, &press));
            m.frame(16);
            m.frame(16);
            assert!(reduced || m.bar().0 < 300.0);
            for first in [148, 143, 100] {
                m.act(move || viewport.set((first, first + 39)));
                assert_eq!(m.bar(), (first as f32 * 2.0, 1.0));
            }
            // A jump that changes nothing leaves nothing behind either. The
            // next scroll still shows its line, yet is only a scroll.
            m.act(move || viewport.set((150, 189)));
            assert!(m.core.component_event(map, EventKind::Press, &press));
            m.frame(16);
            m.act(move || viewport.set((130, 169)));
            assert_eq!(m.bar(), (260.0, 1.0));
        }
    }

    thread_local! {
        static REFLOW: Cell<Option<(EditorRange, f32, f32)>> = const { Cell::new(None) };
    }

    #[component]
    fn ReflowFixture() -> impl IntoElement {
        let minimap_shown = signal(false);
        let editor_width = signal(0.0_f32);
        let editor = component_ref::<Editor>();
        let body = (0..40)
            .map(|n| format!("{n:02} {}\n", "a source word ".repeat(7 + n % 19)))
            .collect::<String>();
        on_key("f6", move |_| {
            editor
                .api::<EditorApi>()
                .unwrap()
                .set_scroll_offset(point(px(0.0), px(950.0)));
        });
        on_key("f7", move |_| {
            let api = editor.api::<EditorApi>().unwrap();
            REFLOW.with(|slot| {
                slot.set(Some((
                    api.visible_range(),
                    api.scroll_offset().y.0,
                    editor_width.get(),
                )))
            });
        });
        on_key("f8", move |_| minimap_shown.set(true));
        view()
            .size_full()
            .flex_row()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .on_layout(move |bounds: &Bounds<Points>| editor_width.set(bounds.size.width.0))
                    .child(
                        nsh_base::editor::editor()
                            .component_ref(&editor)
                            .default_value(Some(body.into()))
                            .soft_wrap(true)
                            .anchor_wrap_reflow(true)
                            .font_size(px(16.0))
                            .line_height(px(24.0))
                            .size_full()
                            .min_w(px(0.0)),
                    ),
            )
            .child(when(
                move || minimap_shown.get(),
                || view().w(px(64.0)).flex_shrink_0().h_full(),
            ))
    }

    fn settle_layout(core: &mut Core<ApproxTextEngine>) -> Option<Arc<Keymap>> {
        let mut keys = None;
        let mut events = Vec::new();
        for _ in 0..12 {
            core.take_events(&mut events);
            for event in events.drain(..) {
                match event {
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => core.component_layout(host, id, &listener, frame),
                    JsEvent::Event(id, EventKind::Layout, payload) => {
                        core.component_event(id, EventKind::Layout, &payload);
                    }
                    _ => {}
                }
            }
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::Keymap(keymap) = item {
                        keys = Some(keymap);
                    }
                }
            }
        }
        keys
    }

    #[test]
    fn narrower_minimap_layout_holds_the_top_logical_line() {
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(620.0),
                height: px(480.0),
            },
        );
        core.mount_root(&Root::new::<ReflowFixture>(|| ()));
        let keys = settle_layout(&mut core).unwrap();
        let press = |core: &mut Core<ApproxTextEngine>, key| {
            let key = Keystroke::parse_with(key, false).unwrap();
            let command = keys.find(key, true, false).fired().unwrap();
            assert!(core.component_event(
                ROOT_ID,
                EventKind::KeyCommand,
                &EventPayload::Value(PayloadValue::Number(command as f64))
            ));
            settle_layout(core);
        };
        press(&mut core, "f6");
        press(&mut core, "f7");
        let (before, old_y, old_width) = REFLOW.with(Cell::take).unwrap();
        assert!(
            before.start.line > 0,
            "the fixture must be below the first folded display rows"
        );
        press(&mut core, "f8");
        press(&mut core, "f7");
        let (after, new_y, new_width) = REFLOW.with(Cell::take).unwrap();
        assert!(
            old_width > 400.0 && ((old_width - new_width) - 64.0).abs() < 1.0,
            "editor layout width must shrink by 64 DIP: {old_width} to {new_width}"
        );
        assert_ne!(
            old_y, new_y,
            "the fixture must actually rewrap above the viewport"
        );
        assert_eq!(before.start.line, after.start.line);
    }
}
