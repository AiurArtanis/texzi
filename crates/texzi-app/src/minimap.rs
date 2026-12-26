use super::{frame, secondary_foreground, selected_surface};
use crate::editor_owner::NativeView;
use nsh_core::{AccessibilityRole, PointerEvents, PressEvent, prelude::*};
use std::rc::Rc;
use texzi_document::Body;

const MAX_BANDS: usize = 80;
const MAX_PREFIX: usize = 72;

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
    let target = Rc::new(navigate);
    let pointer = target.clone();
    let focused = signal(false);
    let height = signal(0.0_f32);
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
            view()
                .absolute()
                .pointer_events(PointerEvents::None)
                .accessible(false)
                .left_0()
                .right_0()
                .top(move || relative(extent.get().0))
                .h(move || relative(extent.get().1))
                .min_h(px(3.0))
                .bg(selected_surface),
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
