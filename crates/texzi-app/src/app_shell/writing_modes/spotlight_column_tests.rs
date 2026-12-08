use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{ApproxTextEngine, Core, MountItem, NodeId, element::Environment, element::Root};
use std::collections::HashSet;

const SOURCE: &str = "Anchor text in the current paragraph.\r\n\r\nA second paragraph.\n";

#[derive(Clone, Copy)]
struct Case {
    rich: bool,
    bookshelf: bool,
}

thread_local! {
    static CASE: Cell<Case> = const { Cell::new(Case { rich: false, bookshelf: true }) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
        const { RefCell::new(None) };
}

#[component]
fn SpotlightColumnWorkbench() -> impl IntoElement {
    let case = CASE.get();
    let shell = Shell::new();
    let layout = if case.bookshelf {
        "bookshelf"
    } else {
        "modern"
    };
    assert!(
        shell
            .settings
            .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
    );
    assert!(
        shell
            .settings
            .apply(settings::LINE_NUMBERS, None, Some(true.into()))
    );
    let left = shell.add_with_mode(
        NativeView::fixture(SOURCE),
        Some("spotlight-column.md".into()),
        Some(case.rich),
    );
    let right = shell.mount_split(&left, case.bookshelf).unwrap();
    if case.rich {
        right.gate.to_rich();
    } else {
        right.gate.to_source();
    }
    shell.focus_group(2);
    shell.toggle_writing_mode(Mode::Spotlight);
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), left, right))));
    render_shell(shell)
}

#[test]
fn spotlight_horizontal_band_stays_with_the_visible_reading_column() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let wide = Size::new(px(1600.0), px(900.0));
    let narrow = Size::new(px(420.0), px(660.0));
    let environment = |window| Environment {
        os: nsh_core::platform::Os::Windows,
        window,
        reduce_motion: true,
        ..Default::default()
    };
    let mut measurements = Vec::new();
    for case in [
        Case {
            rich: false,
            bookshelf: true,
        },
        Case {
            rich: true,
            bookshelf: false,
        },
    ] {
        CASE.set(case);
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(environment(wide));
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));
        let mut bands = HashSet::new();
        let mut paragraphs = HashSet::new();
        let mut settle = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref()
                        == Some("texzi.writing.spotlight-active-paragraph") =>
                {
                    bands.insert(id);
                }
                MountItem::Text { id, text, .. } => {
                    if text.text.contains("Anchor text") {
                        paragraphs.insert(id);
                    } else {
                        paragraphs.remove(&id);
                    }
                }
                MountItem::Delete { id } => {
                    bands.remove(&id);
                    paragraphs.remove(&id);
                }
                _ => {}
            });
            (
                bands.iter().copied().collect::<Vec<NodeId>>(),
                paragraphs.iter().copied().collect::<Vec<NodeId>>(),
            )
        };
        let _ = settle(&mut core);
        let (shell, left, right) =
            MOUNTED.with(|slot| slot.take().expect("mounted Spotlight fixture"));
        for (label, zen, size) in [
            ("ordinary", false, wide),
            ("wide zen", true, wide),
            ("narrow zen", true, narrow),
            ("restored", false, wide),
        ] {
            core.set_viewport(size);
            core.set_environment(environment(size));
            inspect(&mut core, {
                let shell = shell.clone();
                move || shell.zen.set(zen)
            });
            let (bands, paragraphs) = settle(&mut core);
            let active_body = inspect(&mut core, {
                let right = right.clone();
                move || right.body.node().expect("the active editor body")
            });
            let body = core
                .measure(active_body)
                .expect("laid-out active editor body");
            let bands: Vec<_> = bands.iter().filter_map(|&id| core.measure(id)).collect();
            assert_eq!(bands.len(), 1, "only the current pane draws a band");
            let band = bands[0];
            let paragraph = paragraphs
                .iter()
                .filter_map(|&id| core.measure(id))
                .find(|text| {
                    text.page.x >= body.page.x
                        && text.page.x < body.page.x + body.frame.size.width
                        && text.page.y >= body.page.y
                        && text.page.y < body.page.y + body.frame.size.height
                })
                .expect("painted paragraph in the current editor body");
            let right_edge = band.page.x + band.frame.size.width;
            let body_right = body.page.x + body.frame.size.width;
            eprintln!(
                "{} {label}: body={:?}..{body_right:?} band={:?}..{right_edge:?} paragraph={:?}",
                if case.rich { "rich" } else { "source" },
                body.page.x,
                band.page.x,
                paragraph.page.x
            );
            measurements.push((case.rich, label, body, band, paragraph));
        }
        assert_eq!(
            inspect(&mut core, move || {
                [left, right].map(|doc| doc.source.current_body().unwrap().to_utf8())
            }),
            [SOURCE.as_bytes(), SOURCE.as_bytes()]
        );
    }
    for (rich, stage, body, band, paragraph) in measurements {
        let (start, end) = (band.page.x, band.page.x + band.frame.size.width);
        let body_end = body.page.x + body.frame.size.width;
        let paragraph_offset = (paragraph.page.x - start).0;
        assert!(
            start >= body.page.x
                && end <= body_end + px(1.0)
                && (-1.0..=6.0).contains(&paragraph_offset),
            "{rich} {stage}: Spotlight must stay alongside the paragraph within its editor column"
        );
    }
}
