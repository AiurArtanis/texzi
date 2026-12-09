//! Standard Markdown pictures through the disk-backed Windows workbench.
use super::*;
use nsh_core::{EventKind, EventPayload, ImageSource, geometry::DevicePixels};
use nsh_platform_windows::DWriteTextEngine;
use std::{fs, path::PathBuf, time::SystemTime};

const IMAGE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAGElEQVR42mNgaGj7TxEeNWDUgFEDhosBAOf4BR8Ue1sSAAAAAElFTkSuQmCC";
const MIDDLE: &str = "\u{feff}QA114 A\r\n\r\n![single](local.png)\n\nQA114 B\r\n\r\n> QA114 quote\n\n- QA114 list one\n- QA114 list two\r\n\r\n![mixed](local.png) QA114 attached prose\n\nQA114 end\r\n";
const FIRST: &str = "![single](local.png)\n\nQA114 end\n\n";
const LAST: &str = "QA114 before last\r\n\r\n![single](local.png)\r\n";

thread_local! {
    static PATH: RefCell<PathBuf> = RefCell::default();
}

#[component]
fn ImageRhythmWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let path = PATH.with_borrow(Clone::clone);
    let source = NativeView::open_file(&path).expect("open the Markdown source");
    let doc = shell.add_with_mode(source, Some(path), Some(true));
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[derive(Default)]
struct Capture {
    parents: HashMap<NodeId, NodeId>,
    text: HashMap<NodeId, String>,
    card_headers: HashMap<String, NodeId>,
    images: HashMap<NodeId, ImageSource>,
    scroll: Option<NodeId>,
    toolbar: Option<NodeId>,
}

impl Capture {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        settle_layout(core, |item| match item {
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::Remove { id } => {
                self.parents.remove(&id);
            }
            MountItem::Delete { id } => {
                self.parents.remove(&id);
                self.text.remove(&id);
                self.images.remove(&id);
                self.card_headers.retain(|_, node| *node != id);
            }
            MountItem::Text { id, text, .. } => {
                self.text.insert(id, text.text.clone());
            }
            MountItem::ViewProps { id, props } => {
                match props.test_id.as_deref() {
                    Some("rich-editor-document-scroll") => self.scroll = Some(id),
                    Some("texzi.rich.sticky-toolbar") => self.toolbar = Some(id),
                    _ => {}
                }
                if let Some(alt) = props.accessibility.label.as_deref().and_then(|label| {
                    label
                        .strip_prefix("选择图片以编辑属性：")
                        .and_then(|label| label.strip_suffix(" · local.png"))
                }) {
                    self.card_headers.insert(alt.to_owned(), id);
                }
            }
            MountItem::Image {
                id,
                source: Some(source),
                ..
            } => {
                if source.uri.ends_with("local.png") {
                    self.images.insert(id, source);
                }
            }
            _ => {}
        });
    }

    fn deliver_local_picture(&self, core: &mut Core<DWriteTextEngine>, local: &std::path::Path) {
        assert!(
            !self.images.is_empty(),
            "the editor requested the named image"
        );
        for (&id, source) in &self.images {
            assert_eq!(std::path::Path::new(&*source.uri), local);
            let bytes = fs::read(local).unwrap();
            assert_eq!(
                nsh_platform_windows::pasted_raster_mime(&bytes),
                Some("image/png")
            );
            let size = nsh_core::platform::clipboard::image_size(&bytes).unwrap();
            assert_eq!(size, (16, 16));
            assert!(core.component_event(
                id,
                EventKind::Load,
                &EventPayload::Image(Size::new(
                    DevicePixels(size.0 as i32),
                    DevicePixels(size.1 as i32),
                ))
            ));
        }
    }

    fn marker(&self, label: &str) -> NodeId {
        self.text
            .iter()
            .find(|(_, text)| text.as_str() == label)
            .map(|(&id, _)| id)
            .unwrap_or_else(|| panic!("missing marker: {label}"))
    }

    fn ancestry(&self, mut id: NodeId) -> Vec<NodeId> {
        let mut chain = vec![id];
        while let Some(&parent) = self.parents.get(&id) {
            chain.push(parent);
            id = parent;
        }
        chain
    }

    fn block_and_flow(&self, id: NodeId) -> (NodeId, NodeId) {
        let chain = self.ancestry(id);
        let scroll = self.scroll.expect("document scroll");
        let index = chain
            .iter()
            .position(|&node| node == scroll)
            .unwrap_or_else(|| panic!("node {id} does not descend from the scroller: {chain:?}"));
        // The scroll content holds a separate intrinsic-height document flow.
        (chain[index - 3], chain[index - 2])
    }
}

#[derive(Debug)]
struct Measure {
    top_gap: f32,
    bottom_gap: f32,
    card_to_block_bottom: f32,
    mixed_card_width: Option<f32>,
    last_plain_gap: Option<f32>,
    quote_to_list: Option<f32>,
    list_item_gap: Option<f32>,
}

fn measure(capture: &Capture, core: &Core<DWriteTextEngine>, case: &str) -> Measure {
    let card = capture.parents[&capture.card_headers["single"]];
    let (paragraph, flow) = capture.block_and_flow(card);
    let at = |node| {
        core.measure(node)
            .unwrap_or_else(|| panic!("unmeasured view {node}"))
    };
    let body = |label| at(capture.block_and_flow(capture.marker(label)).0);
    let bottom = |view: nsh_core::Measurement| view.page.y.0 + view.frame.size.height.0;
    let frame = at(paragraph);
    let card = at(card);
    let top_gap = match case {
        "middle" => frame.page.y.0 - bottom(body("QA114 A")),
        "first" => frame.page.y.0 - bottom(at(capture.toolbar.unwrap())),
        _ => frame.page.y.0 - bottom(body("QA114 before last")),
    };
    let bottom_gap = match case {
        "middle" => body("QA114 B").page.y.0 - bottom(frame),
        "first" => body("QA114 end").page.y.0 - bottom(frame),
        _ => bottom(at(flow)) - bottom(frame),
    };
    let mixed_card_width = capture
        .card_headers
        .get("mixed")
        .map(|header| at(capture.parents[header]).frame.size.width.0);
    let last_plain_gap = (case != "last").then(|| {
        let last = capture
            .parents
            .iter()
            .filter(|(_, parent)| **parent == flow)
            .filter_map(|(&id, _)| core.measure(id))
            .max_by(|a, b| a.page.y.0.total_cmp(&b.page.y.0))
            .expect("terminal ordinary block");
        bottom(at(flow)) - bottom(last)
    });
    let (quote_to_list, list_item_gap) = if case == "middle" {
        let quote = body("QA114 quote");
        let list = body("QA114 list one");
        let item_gap = at(capture.marker("QA114 list two")).page.y.0
            - bottom(at(capture.marker("QA114 list one")));
        (Some(list.page.y.0 - bottom(quote)), Some(item_gap))
    } else {
        (None, None)
    };
    eprintln!("image rhythm {case}: block={frame:?} card={card:?}");
    Measure {
        top_gap,
        bottom_gap,
        card_to_block_bottom: bottom(frame) - bottom(card),
        mixed_card_width,
        last_plain_gap,
        quote_to_list,
        list_item_gap,
    }
}

#[test]
fn standard_picture_rhythm_uses_one_block_gap_at_both_zooms() {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("texzi-image-rhythm-{}-{stamp}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let png = directory.join("local.png");
    fs::write(
        &png,
        nsh_core::platform::clipboard::decode_data_uri(IMAGE)
            .unwrap()
            .1,
    )
    .unwrap();
    let mut measurements = Vec::new();

    for (case, raw) in [("middle", MIDDLE), ("first", FIRST), ("last", LAST)] {
        let size = Size::new(px(960.0), px(720.0));
        let path = directory.join(format!("{case}.md"));
        fs::write(&path, raw.as_bytes()).unwrap();
        PATH.with_borrow_mut(|source| *source = path.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(DWriteTextEngine::default(), size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<ImageRhythmWorkbench>(|| ()));
        let mut capture = Capture::default();
        capture.settle(&mut core);
        capture.deliver_local_picture(&mut core, &png);
        capture.settle(&mut core);
        let (_, doc) = MOUNTED.with(|slot| slot.take().unwrap());
        let revision = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                let api = doc
                    .rich_reference
                    .api::<RichEditorApi>()
                    .expect("mounted rich editor");
                let state = api.selection_state();
                let last = state.doc().last_child().unwrap();
                assert_eq!(last.ty().name(), "paragraph");
                if case == "last" {
                    assert_eq!(last.child_count(), 1);
                    assert_eq!(last.first_child().unwrap().ty().name(), "image");
                }
                if case == "first" {
                    assert_eq!(
                        last.child_count(),
                        0,
                        "the final blank line is an empty editable paragraph"
                    );
                }
                doc.source.snapshot().unwrap().revision
            }
        });
        for percent in [100, 150] {
            inspect(&mut core, {
                let doc = doc.clone();
                move || doc.page_zoom.restore_percent(percent)
            });
            capture.settle(&mut core);
            let sample = measure(&capture, &core, case);
            eprintln!("image rhythm {case} zoom={percent}: {sample:?}");
            measurements.push((case, percent, sample));
        }
        let header = capture.card_headers["single"];
        assert!(core.component_event(header, EventKind::Press, &EventPayload::None));
        capture.settle(&mut core);
        let (is_image, saved_revision) = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                let state = doc.gate.session().state();
                let is_image = state
                    .selection()
                    .as_node()
                    .is_some_and(|selection| selection.node().ty().name() == "image");
                (is_image, doc.source.snapshot().unwrap().revision)
            }
        });
        assert!(is_image, "the mounted standard picture remains selectable");
        assert_eq!(saved_revision, revision);
        let source_bytes = inspect(&mut core, move || {
            doc.gate.to_source();
            doc.source.current_body().unwrap().to_utf8()
        });
        capture.settle(&mut core);
        // The Store retains its UTF-8 BOM as file metadata, outside the text body.
        assert_eq!(source_bytes, raw.trim_start_matches('\u{feff}').as_bytes());
        assert_eq!(fs::read(path).unwrap(), raw.as_bytes());
    }

    for (case, percent, sample) in measurements {
        let scale = percent as f32 / 100.0;
        let expected_top = if case == "first" { 16.0 } else { 22.0 * scale };
        assert!(
            (sample.top_gap - expected_top).abs() <= 1.0,
            "{case} {percent}: {sample:?}"
        );
        assert!(
            (sample.bottom_gap - 10.0 * scale).abs() <= 1.0,
            "{case} {percent}: {sample:?}"
        );
        assert!(
            sample.card_to_block_bottom.abs() <= 1.0,
            "{case} {percent}: {sample:?}"
        );
        if let Some(gap) = sample.last_plain_gap {
            assert!(
                gap.abs() <= 1.0,
                "{case} {percent}: terminal plain gap {gap}"
            );
        }
        if let Some(width) = sample.mixed_card_width {
            assert!((width - 32.0).abs() <= 1.0, "{case} {percent}: {sample:?}");
            assert!((sample.list_item_gap.unwrap() - 3.0 * scale).abs() <= 1.0);
            assert!((sample.quote_to_list.unwrap() - 16.0 * scale).abs() <= 1.0);
        }
    }
}
