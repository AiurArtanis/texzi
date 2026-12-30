use super::*;
use crate::app_shell::reading_column_tests::{inspect as on_mount, settle_layout};
use nsh_core::{
    PressEvent, TextEngine,
    canvas::{CanvasFont, measure_line},
    platform::{Idiom, InputModality},
};
use nsh_platform_windows::DWriteTextEngine;

const FULL: &str = "文字工具箱";
const SHORT: &str = "工具箱";
const CLOSE: &str = "关闭文字工具箱";
const TOOLBOX_HANDLE: &str = "调整文字工具箱宽度";
const LIBRARY_HANDLE: &str = "调整资源管理器宽度";

thread_local! {
    static START_WIDTH: Cell<f32> = const { Cell::new(0.0) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, ElementRef)>> = const { RefCell::new(None) };
}

#[component]
fn HeaderWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    shell.add_with_mode(
        NativeView::fixture(LEFT),
        Some(r"C:\texzi-test\toolbox-heading.md".into()),
        Some(true),
    );
    shell.toolbox_width.set(Some(START_WIDTH.get()));
    shell.toolbox_open.set(true);
    let root = element_ref();
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), root))));
    view()
        .size_full()
        .element_ref(&root)
        .flex_row()
        .child(super::super::super::file_sidebar(shell.clone(), false))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(super::super::super::groups(shell)),
        )
}

fn press_at(
    core: &mut Core<DWriteTextEngine>,
    root: ElementRef,
    page: Point<Points>,
) -> Vec<NodeId> {
    on_mount(core, move || {
        drop(root.press_at(PressEvent {
            page_position: page,
            clicks: 1,
            ..Default::default()
        }));
    });
    let _ = core.commit();
    let mut events = Vec::new();
    core.take_events(&mut events);
    let mut hits = Vec::new();
    for event in events {
        if let JsEvent::Event(id, EventKind::Press, payload) = event {
            hits.push(id);
            core.component_event(id, EventKind::Press, &payload);
        }
    }
    hits
}

fn check_header(width: f32, scale: f32, expected: &str) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let env = Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size(px(1100.0), px(700.0)),
        font_scale: scale,
        ..Default::default()
    };
    let engine = DWriteTextEngine::default();
    let mut core = Core::new(DWriteTextEngine::default(), env.window);
    core.set_font_scale(scale);
    core.set_environment(env);
    core.set_task_runtime(runtime.handle().clone());
    START_WIDTH.set(width);
    // Measure with the same palette supplied to the mounted workbench, even when
    // the zoomed header hides its text and there is no visible title run.
    let palette = crate::origami::initial_tokens();
    let family =
        nsh_core::css_font_families(palette.font("font-sans").expect("Origami UI font").as_ref());
    let title_size = crate::origami::font_size("meta") * scale;
    let font =
        CanvasFont::parse(&format!("600 {title_size}px {family}")).expect("Origami header font");
    let measured = (
        measure_line(&engine, &font, FULL).0,
        measure_line(&engine, &font, SHORT).0,
    );
    core.mount_root(&Root::of::<HeaderWorkbench>().tokens(palette));
    let mut roles = BTreeMap::new();
    let mut titles = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut outlines = BTreeMap::new();
    settle_layout(&mut core, |item| match item {
        MountItem::ViewProps { id, props } => {
            roles.remove(&id);
            if let Some(label @ (FULL | CLOSE | TOOLBOX_HANDLE | LIBRARY_HANDLE)) =
                props.accessibility.label.as_deref()
            {
                roles.insert(id, (label.to_string(), props.accessibility.role));
            }
        }
        MountItem::ViewStyle { id, style } => {
            outlines.insert(id, (style.outline.width.0, style.outline.offset.0));
        }
        MountItem::Text {
            id, text, layout, ..
        } => {
            titles.remove(&id);
            if matches!(text.text.as_str(), FULL | SHORT) {
                titles.insert(id, (text, engine.lines(&layout)));
            }
        }
        MountItem::Insert { parent, child, .. } => {
            parents.insert(child, parent);
        }
        MountItem::Remove { id } => {
            parents.remove(&id);
        }
        MountItem::Delete { id } => {
            roles.remove(&id);
            titles.remove(&id);
            parents.remove(&id);
        }
        _ => {}
    });
    let unique = |name: &str, role: AccessibilityRole| {
        let mut found = roles.iter().filter(|(_, (s, r))| s == name && *r == role);
        let id = *found.next().expect("accessible group or close button").0;
        assert!(found.next().is_none(), "duplicate accessible {name}");
        id
    };
    unique(FULL, AccessibilityRole::Group);
    let close_id = unique(CLOSE, AccessibilityRole::Button);
    let (shell, root) = MOUNTED.with(|slot| slot.take().unwrap());
    let host = shell.sidebar_host;
    let host = on_mount(&mut core, move || host.node().unwrap());
    let row_id = std::iter::successors(parents.get(&close_id).copied(), |id| {
        parents.get(id).copied()
    })
    .find(|id| (core.measure(*id).unwrap().frame.size.height.0 - 33.0).abs() < 0.6)
    .expect("33-DIP header above the button");
    let row = core.measure(row_id).unwrap();
    let button = core.measure(close_id).unwrap();
    let near = |actual: f32, expected: f32| {
        assert!((actual - expected).abs() < 0.75, "{actual} vs {expected}")
    };
    near(core.measure(host).unwrap().frame.size.width.0, width);
    near(button.frame.size.width.0, 24.0);
    near(button.frame.size.height.0, 24.0);
    near((button.page.y - row.page.y).0, 4.5);
    let padding = if expected == FULL { 16.0 } else { 8.0 };
    let actual: Vec<_> = titles
        .iter()
        .filter(|(id, _)| {
            std::iter::successors(Some(**id), |id| parents.get(id).copied())
                .any(|ancestor| ancestor == row_id)
        })
        .collect();
    eprintln!(
        "header pane={width} scale={scale} row={} measured(full,short)={measured:?} title={:?} close_x={}",
        row.frame.size.width.0,
        actual
            .iter()
            .map(|(_, (t, _))| t.text.as_str())
            .collect::<Vec<_>>(),
        button.page.x.0
    );
    assert_eq!(actual.len(), usize::from(!expected.is_empty()));
    let room_after_close = row.frame.size.width.0 - 24.0 - 4.0;
    if let Some((id, (text, lines))) = actual.first() {
        assert_eq!(text.text, expected);
        assert_eq!(text.spans[0].style.font_weight, 600);
        assert_eq!(lines.len(), 1);
        // DirectWrite returns UTF-16 offsets; Core takes the line text from the mount.
        let units: Vec<_> = text.text.encode_utf16().collect();
        let line = &lines[0];
        assert_eq!((line.start, line.end as usize), (0, units.len()));
        assert_eq!(
            String::from_utf16(&units[line.start as usize..line.end as usize]).unwrap(),
            expected
        );
        assert!(line.width.0 > 0.0);
        let start = core.measure(**id).unwrap().page.x + lines[0].x;
        near((start - row.page.x).0, padding);
        assert!(
            (button.page.x - start - lines[0].width).0 >= 3.75,
            "visible title touches close button"
        );
        if expected == SHORT {
            assert!(measured.0 + 32.0 > room_after_close);
        }
    } else {
        assert!(
            measured.1 + 16.0 > room_after_close,
            "the compact title would still fit"
        );
    }
    near(
        (row.page.x + row.frame.size.width - button.page.x - button.frame.size.width).0,
        padding,
    );

    {
        core.set_input_modality(InputModality::Keyboard);
        core.set_states(close_id, nsh_core::tailwind::state::FOCUSED);
        settle_layout(&mut core, |item| {
            if let MountItem::ViewStyle { id, style } = item {
                outlines.insert(id, (style.outline.width.0, style.outline.offset.0));
            }
        });
        let (stroke, offset) = outlines[&close_id];
        near(stroke, 2.0);
        let (&band_id, _) = roles
            .iter()
            .find(|(_, (s, role))| {
                matches!(s.as_str(), TOOLBOX_HANDLE | LIBRARY_HANDLE)
                    && *role == AccessibilityRole::Adjustable
            })
            .expect("mounted trailing resize band");
        let band = core.measure(band_id).unwrap();
        near(band.frame.size.width.0, 5.0);
        let button_end = button.page.x + button.frame.size.width;
        let box_gap = (band.page.x - button_end).0;
        let ring_gap = box_gap - offset - stroke;
        let band_center = band.page.x + band.frame.size.width * 0.5;
        let y = button.page.y + px(12.0);
        eprintln!(
            "close pane={width} scale={scale} button_end={} band_start={} band_center={} nominal_gap={box_gap} focus_stroke={stroke} focus_offset={offset} outline_gap={ring_gap}",
            button_end.0, band.page.x.0, band_center.0
        );
        assert!(box_gap >= 0.0, "resize band overlaps the target");
        assert!(
            button_end.0 + offset + stroke < band_center.0,
            "the keyboard outline covers the resize band center"
        );
        let hover = |core: &mut Core<DWriteTextEngine>, p: Point<Points>| {
            on_mount(core, move || {
                let mut mouse = nsh_core::MouseEvent::default();
                mouse.page_position = p;
                root.hover_at(Some(mouse));
            });
            let _ = core.commit();
            let mut events = Vec::new();
            core.take_events(&mut events);
            let mut entered = Vec::new();
            for event in events {
                if let JsEvent::Event(
                    id,
                    kind @ (EventKind::MouseEnter | EventKind::MouseLeave),
                    payload,
                ) = event
                {
                    core.component_event(id, kind, &payload);
                    if kind == EventKind::MouseEnter {
                        entered.push(id);
                    }
                }
            }
            entered
        };
        assert!(!hover(&mut core, point(button.page.x + px(12.0), y)).contains(&band_id));
        let entered = hover(&mut core, point(band_center, y));
        assert!(entered.contains(&band_id));
        assert!(!entered.contains(&close_id));
        assert!(!press_at(&mut core, root, point(band_center, y)).contains(&close_id));
        assert!(!press_at(&mut core, root, point(button.page.x - px(2.0), y)).contains(&close_id));
        let current = shell.clone();
        assert!(on_mount(&mut core, move || current.toolbox_visible()));
        assert_eq!(
            press_at(&mut core, root, point(button.page.x + px(23.0), y)),
            vec![close_id]
        );
        settle_layout(&mut core, |_| {});
        assert!(!on_mount(&mut core, move || shell.toolbox_visible()));
    }
}

#[test]
fn wide_header_renders_full_chinese_title_in_directwrite() {
    check_header(158.4, 1.0, FULL);
}

#[test]
fn compact_header_renders_short_chinese_title_at_108() {
    check_header(108.0, 1.0, SHORT);
}

#[test]
fn compact_header_renders_short_chinese_title_at_88() {
    check_header(88.0, 1.0, SHORT);
}

#[test]
fn large_type_at_88_preserves_the_named_focusable_close_target() {
    check_header(88.0, 2.0, "");
}
