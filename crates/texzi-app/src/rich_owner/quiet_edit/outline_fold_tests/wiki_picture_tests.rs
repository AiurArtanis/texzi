//! Real mounted image-source requests and the Windows bitmap decoder; no HWND.
use super::*;
use crate::rich_projection::wiki_images;
use nsh_core::geometry::DevicePixels;
use std::path::Path;
thread_local! {
    static FILES: RefCell<Option<(PathBuf,PathBuf)>>= const {RefCell::new(None)};
    static LOADS:RefCell<Vec<(u32,u32,u32)>>=const {RefCell::new(Vec::new())};
}
pub(super) fn paths() -> Option<(PathBuf, PathBuf)> {
    FILES.with_borrow(Clone::clone)
}
pub(super) fn deliver(core: &mut Core<DWriteTextEngine>, id: u32, source: &nsh_core::ImageSource) {
    let local;
    let bytes = if let Some(data) = &source.data {
        data.bytes()
    } else {
        let (left, right) = paths().expect("named synthetic image fixture");
        let expected = [left, right].map(|doc| doc.parent().unwrap().join("资料 图片/picture.png"));
        let name = Path::new(&*source.uri);
        let path = expected
            .iter()
            .find(|p| p.as_path() == name)
            .expect("test image must belong to this fixture");
        local = fs::read(path).unwrap();
        &local
    };
    // This platform helper actually decodes pixels through the Windows display
    // decoder. It does not read or write the system clipboard.
    let (w, h) = if nsh_core::svg::sniff(bytes) {
        let raster = nsh_core::svg::rasterize(bytes, 128).unwrap();
        assert_eq!((raster.width, raster.height), (128, 64));
        assert!(raster.pixels.iter().any(|&v| v != 0));
        let size = nsh_core::svg::reported_size(nsh_core::svg::size(bytes).unwrap());
        (size.width.0 as u32, size.height.0 as u32)
    } else {
        assert_eq!(
            nsh_platform_windows::pasted_raster_mime(bytes),
            Some("image/png")
        );
        nsh_core::platform::clipboard::image_size(bytes).unwrap()
    };
    LOADS.with_borrow_mut(|v| v.push((id, w, h)));
    core.component_event(
        id,
        EventKind::Load,
        &EventPayload::Image(Size::new(DevicePixels(w as i32), DevicePixels(h as i32))),
    );
}
const RAW: &str = "\u{feff}start &amp; here\r\n\r\n![[./资料 图片/picture.png| 120x80 ]]\n\n![[./资料 图片/picture.png|author alias]]\r\n\r\n![[missing.png]]\n\n![[notes.pdf]]\n\n\\![[./资料 图片/picture.png]]\n\n`![[./资料 图片/picture.png]]`\n\n~~~md\n![[./资料 图片/picture.png]]\n~~~\n\nend\r\n";
const PNG1: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgSGj4DwADJAHgh2eUVgAAAABJRU5ErkJggg==";
const PNG16: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAGElEQVR42mNgaGj7TxEeNWDUgFEDhosBAOf4BR8Ue1sSAAAAAElFTkSuQmCC";
fn folder() -> PathBuf {
    std::env::temp_dir().join(format!(
        "texzi-wiki-picture-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = folder();
        for (name, encoded) in [("east", PNG1), ("west", PNG16)] {
            let dir = root.join(name);
            fs::create_dir_all(dir.join("资料 图片")).unwrap();
            fs::write(dir.join("article.md"), RAW).unwrap();
            fs::write(
                dir.join("./资料 图片/picture.png"),
                nsh_core::platform::clipboard::decode_data_uri(encoded)
                    .unwrap()
                    .1,
            )
            .unwrap();
            fs::write(dir.join("notes.pdf"), b"normal attachment fixture").unwrap();
        }
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        FILES.with_borrow_mut(|p| *p = None);
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn image_positions(node: &nsh_base::rich_editor::model::Node) -> Vec<(usize, String, Option<f64>)> {
    let mut items = Vec::new();
    node.descendants(&mut |child, pos, _, _| {
        if let Some(raw) = child
            .attrs()
            .get(wiki_images::SPELLING)
            .and_then(serde_json::Value::as_str)
        {
            items.push((pos, raw.to_owned(), child.attrs()["width"].as_f64()));
        }
        true
    });
    items
}
#[test]
fn wiki_picture_named_paragraphs_load_own_pixels_and_keep_original_bytes() {
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    FILES.with_borrow_mut(|p| *p = Some((east.clone(), west.clone())));
    LOADS.with_borrow_mut(Vec::clear);
    with_doc(RAW, |m| {
        let state = m.sessions()[0].state();
        let items = image_positions(state.doc());
        eprintln!("wiki projected atoms {items:?}");
        assert_eq!(
            items.iter().map(|i| i.2).collect::<Vec<_>>(),
            [Some(120.), None, None, None],
            "only standalone embeds become preview or fallback nodes"
        );
        for (i, raw, key) in [
            (2, "![[missing.png]]", "image.missingEmbed"),
            (3, "![[notes.pdf]]", "image.linkEmbed"),
        ] {
            assert_eq!(items[i].1, raw);
            let label = crate::i18n::format(key, &[("name", &raw)]);
            assert_eq!(m.named(&label).len(), 2, "{label} {:?}", m.labels);
        }
        let norm = RAW.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let projection = Projection::parse(state.schema(), norm.clone()).unwrap();
        for (at, raw, _) in items {
            let byte = norm.find(&raw).unwrap();
            assert_eq!(projection.source_position(at), Some(byte));
            assert_eq!(projection.source_position(at + 1), Some(byte + raw.len()));
        }
        for _ in 0..200 {
            if LOADS.with_borrow(Vec::len) >= 4 {
                break;
            }
            m.settle();
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let loads = LOADS.with_borrow(Clone::clone);
        assert!(
            loads
                .iter()
                .any(|&(id, w, h)| m.left(id) && (w, h) == (1, 1))
                && loads
                    .iter()
                    .any(|&(id, w, h)| !m.left(id) && (w, h) == (16, 16)),
            "mounted pane pixels {loads:?}"
        );
        assert_eq!(
            m.action(|(_, g)| g[0].wiki_images.borrow().content_reads()),
            1
        );
        let probes = m.action(|(_, g)| g[0].wiki_images.borrow().probes());
        assert_eq!(probes, 2, "one present and one missing picture");
        assert_eq!(m.save(), RAW.as_bytes());
        let pos = m.position("end") + 3;
        m.place(pos, pos);
        let before = LOADS.with_borrow(Vec::len);
        m.type_q();
        assert_eq!(m.save(), RAW.replace("end\r\n", "endQ\r\n").as_bytes());
        assert_eq!(
            m.action(|(_, g)| g[0].wiki_images.borrow().probes()),
            probes
        );
        assert_eq!(
            LOADS.with_borrow(Vec::len),
            before,
            "unchanged picture had another mount/load request"
        );
        assert_eq!(
            m.action(|(_, g)| g[0].wiki_images.borrow().content_reads()),
            1
        );
        m.undo();
        assert_eq!(m.save(), RAW.as_bytes());
        assert_eq!(fs::read(&west).unwrap(), RAW.as_bytes());
        eprintln!(
            "wiki-picture mounted={loads:?} initial_file_targets={probes} initial_content_reads=1 neighbor_key_additional_probes=0 neighbor_key_additional_content_reads=0"
        );
    });
}

#[test]
fn wiki_picture_quiet_oracle_and_unnamed_literal_document() {
    let f = Fixture::new();
    let folder = f.0.join("east");
    let mut q =
        quiet_core::markdown::parse_file(RAW.trim_start_matches('\u{feff}'), "article", None);
    quiet_core::markdown::wiki_images(&mut q.blocks, &folder, None);
    let rows: Vec<_> = q
        .blocks
        .iter()
        .map(|b| match &b.kind {
            quiet_core::model::BlockKind::Image {
                src,
                width,
                caption,
                ..
            } => format!(
                "image {:?} {:?} {:?}",
                Path::new(src).file_name().unwrap(),
                width,
                caption
            ),
            _ => format!("{:?}", b.text.text),
        })
        .collect();
    eprintln!("quiet ordered blocks {rows:?}");
    assert!(rows[1].contains("Some(120.0) None") && rows[2].contains("None None"));
    assert!(rows.iter().any(|s| s.contains("![[missing.png]]")));
    assert!(rows.iter().any(|s| s.contains("![[notes.pdf]]")));
    // The original importer drops inline marks/escapes before wiki_walk.
    // Keep the actual authored syntax editable in Texzi.
    assert!(rows[5].starts_with("image") && rows[6].starts_with("image"));
    assert!(rows[7].contains("![[") && !rows[7].starts_with("image"));
    let manager = crate::rich_projection::manager();
    let p = Projection::parse(manager.schema(), RAW.trim_start_matches('\u{feff}').into()).unwrap();
    assert!(image_positions(&p.doc).is_empty());
    assert!(
        p.doc
            .text_content()
            .contains("![[./资料 图片/picture.png|author alias]]")
    );
}

#[test]
fn a_drag_between_two_wiki_pictures_moves_the_author_tokens_and_undo_restores_them() {
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    FILES.with_borrow_mut(|paths| *paths = Some((east, west.clone())));
    with_doc(RAW, |workbench| {
        let items = image_positions(workbench.sessions()[0].state().doc());
        assert_eq!(items.len(), 4);
        let first = &items[0].1;
        let second = &items[1].1;
        let before = format!("{first}\n\n{second}");
        let after = format!("{second}\n\n{first}");
        assert!(RAW.contains(&before));
        super::drag_readonly::drag(workbench, items[0].0 - 1, items[1].0 - 1, true);
        assert_eq!(
            workbench.save(),
            RAW.replacen(&before, &after, 1).as_bytes()
        );
        workbench.undo();
        assert_eq!(workbench.save(), RAW.as_bytes());
        assert_eq!(fs::read(&west).unwrap(), RAW.as_bytes());
    });
}

#[test]
fn image_width_drag_preserves_target_spelling_neighbors_and_original_png() {
    let regular = "![画 &amp; 像|300x200](<./资料 图片/picture.png> '题 名')";
    let plain = "![并列图](<./资料 图片/picture.png> \"次图\")";
    let wiki = "![[./资料 图片/picture.png| 120x80 ]]";
    let bare = "![[./资料 图片/picture.png]]";
    let alias = "![[./资料 图片/picture.png|作者别名]]";
    let raw = format!(
        "\u{feff}界 &amp;\r\n\r\n{regular}\n\n{plain}\r\n\r\n{wiki}\n\n{bare}\n\n{alias}\n\n尾"
    );
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    let asset = east.parent().unwrap().join("资料 图片/picture.png");
    let source_png = fs::read(&asset).unwrap();
    fs::write(&east, &raw).unwrap();
    FILES.with_borrow_mut(|f| *f = Some((east, west.clone())));
    with_doc(&raw, |w| {
        for (token, expected) in [
            (regular, regular.replace("300x200", "340x200")),
            (plain, plain.replace("并列图]", "并列图|56]")),
            (wiki, wiki.replace("120x80", "160x80")),
            (bare, bare.replace("]]", "|41]]")),
        ] {
            let pos = w.action({
                let at = raw
                    .trim_start_matches('\u{feff}')
                    .replace("\r\n", "\n")
                    .find(token)
                    .unwrap();
                move |(_, g)| {
                    let o = g[0].active.borrow().as_ref().unwrap().clone();
                    let p = o.projection.borrow();
                    p.rich_position(at).expect("source image start")
                }
            });
            w.action(move |(_, g)| crate::rich_images::select_image(&g[0].session(), pos).unwrap());
            let grip = (0..120)
                .find_map(|_| {
                    w.settle();
                    let found = w
                        .named("拖动调整图片宽度")
                        .into_iter()
                        .find(|id| w.left(*id));
                    if found.is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(3));
                    }
                    found
                })
                .unwrap_or_else(|| panic!("no resize control for {token}, got {:?}", w.labels));
            let frame = w.core.measure(grip).expect("actual resize control");
            let start = frame.page + Point::new(px(6.), px(6.));
            let end = start + Point::new(px(40.), px(0.));
            let width_before = w.core.measure(w.parents[&grip]).unwrap().frame.size.width.0;
            use nsh_core::TouchPhase;
            for (phase, page, time) in [
                (TouchPhase::Start, start, 0.),
                (TouchPhase::Move, end, 20.),
                (TouchPhase::End, end, 40.),
            ] {
                super::drag_readonly::touch(w, grip, phase, page, start, time);
            }
            let mut width_after = None;
            for _ in 0..120 {
                w.settle();
                width_after = w
                    .named("拖动调整图片宽度")
                    .into_iter()
                    .find(|id| w.left(*id))
                    .and_then(|id| w.core.measure(*w.parents.get(&id)?))
                    .map(|m| m.frame.size.width.0);
                if width_after.is_some_and(|n| n > width_before) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            eprintln!("resize-layout {token} before={width_before} after={width_after:?}");
            if token == bare || token == wiki || token == plain {
                assert!(
                    (width_after.unwrap() - width_before - 40.).abs() <= 1.,
                    "{token}"
                );
            }
            let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
            let after = raw.replacen(token, &expected, 1);
            assert_eq!(
                String::from_utf8(w.save()).unwrap(),
                after,
                "{token}: {status}"
            );
            w.undo();
            assert_eq!(w.save(), raw.as_bytes());
            w.key("ctrl+shift+z");
            assert_eq!(w.save(), after.as_bytes());
            w.undo();
            assert_eq!(w.save(), raw.as_bytes());
        }
        assert_eq!(fs::read(asset).unwrap(), source_png);
        assert_eq!(fs::read(west).unwrap(), RAW.as_bytes());
    });
}

#[test]
fn oversized_authored_image_drag_starts_at_the_visible_edge() {
    let token = "![宽图|1800x200](<./资料 图片/picture.png> '题 名')";
    let raw = format!("\u{feff}原 &amp; 文\r\n\r\n{token}\n\n尾");
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    fs::write(&east, &raw).unwrap();
    FILES.with_borrow_mut(|f| *f = Some((east, west.clone())));
    with_doc(&raw, |w| {
        let pos = w.position(token);
        let select = |w: &mut Mounted| {
            w.action(move |(_, g)| crate::rich_images::select_image(&g[0].session(), pos).unwrap());
        };
        select(w);
        let measure = |w: &mut Mounted| {
            for _ in 0..120 {
                w.settle();
                if let Some(id) = w
                    .named("拖动调整图片宽度")
                    .into_iter()
                    .find(|id| w.left(*id))
                    && let Some(bounds) = w.core.measure(id)
                    && let Some(frame) = w.core.measure(w.parents[&id])
                {
                    return (
                        id,
                        bounds.page + Point::new(px(6.), px(6.)),
                        frame.frame.size.width.0,
                    );
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            panic!("missing selected image resize control");
        };
        let history = |w: &mut Mounted| {
            w.action(|(s, _)| {
                (
                    s.snapshot().unwrap().revision,
                    s.is_dirty().unwrap(),
                    s.can_history(),
                )
            })
        };
        let initial = history(w);
        assert_eq!((initial.1, initial.2), (false, (false, false)));
        w.core.set_viewport(Size::new(px(4000.), px(600.)));
        let (_, _, wide) = measure(w);
        assert!((wide - 1800.).abs() <= 1., "wide frame {wide}");
        w.core.set_viewport(Size::new(px(1000.), px(600.)));
        let (id, start, before) = measure(w);
        let pane = w.core.measure(w.named("fold-left")[0]).unwrap();
        assert!(
            before > 80. && before <= pane.frame.size.width.0,
            "actual pane {pane:?}, image {before}"
        );
        assert!(start.x >= pane.page.x && start.x < pane.page.x + pane.frame.size.width);
        assert_eq!(history(w), initial, "resizing created a change or history");
        assert_eq!(w.save(), raw.as_bytes());
        eprintln!(
            "resize frames wide={wide} narrow_group={} narrow_image={before} grip_center={}",
            pane.frame.size.width.0, start.x.0
        );
        use nsh_core::TouchPhase;
        let gesture = |w: &mut Mounted, id, start, dx| {
            let end = start + Point::new(px(dx), px(0.));
            super::drag_readonly::touch(w, id, TouchPhase::Start, start, start, 0.);
            super::drag_readonly::touch(w, id, TouchPhase::Move, end, start, 20.);
            let (_, _, preview) = measure(w);
            super::drag_readonly::touch(w, id, TouchPhase::End, end, start, 40.);
            preview
        };
        gesture(w, id, start, 0.);
        assert_eq!(
            history(w),
            initial,
            "a same-position release created a change"
        );
        assert_eq!(w.save(), raw.as_bytes());
        let (id, start, _) = measure(w);
        let preview = gesture(w, id, start, -40.);
        let (_, _, after) = measure(w);
        let source = String::from_utf8(w.save()).unwrap();
        eprintln!(
            "oversized resize before={before} moved_dx=-40 move_width={preview} release_width={after} disk={source:?}"
        );
        let wanted = (before - 40.).round() as u32;
        assert_eq!(source, raw.replace("1800x200", &format!("{wanted}x200")));
        assert!((preview - (before - 40.)).abs() <= 1.);
        assert!((after - (before - 40.)).abs() <= 1.);
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
        select(w);
        let (id, start, original_width) = measure(w);
        assert!((original_width - before).abs() <= 1.);
        let before_outward = history(w);
        gesture(w, id, start, 2000.);
        assert_eq!(
            w.save(),
            raw.as_bytes(),
            "outward drag at the existing visible limit"
        );
        assert_eq!(
            history(w),
            before_outward,
            "clamped outward drag created history"
        );
        let (id, start, _) = measure(w);
        gesture(w, id, start, -2000.);
        let (_, _, minimum) = measure(w);
        assert!(
            (minimum - 32.).abs() <= 1.,
            "minimum actual width {minimum}"
        );
        assert_eq!(w.save(), raw.replace("1800x200", "32x200").as_bytes());
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
        select(w);
        let (id, start, _) = measure(w);
        let release = start + Point::new(px(-20.), px(0.));
        super::drag_readonly::touch(w, id, TouchPhase::Start, start, start, 0.);
        super::drag_readonly::touch(w, id, TouchPhase::End, release, start, 40.);
        let (_, _, coalesced) = measure(w);
        let expected = (before - 20.).round();
        assert!((coalesced - expected).abs() <= 1.);
        assert_eq!(
            w.save(),
            raw.replace("1800x200", &format!("{expected}x200"))
                .as_bytes()
        );
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
        select(w);
        let after_undo = history(w);
        w.core.set_viewport(Size::new(px(4000.), px(600.)));
        let (_, _, wide_again) = measure(w);
        assert!((wide_again - wide).abs() <= 1.);
        assert_eq!(history(w), after_undo, "widening consumed or added history");
        assert_eq!(w.save(), raw.as_bytes());
        eprintln!(
            "resize frames lower={minimum} coalesced={coalesced} restored_wide={wide_again} history_after_widen={after_undo:?}"
        );
        assert_eq!(fs::read(west).unwrap(), RAW.as_bytes());
    });
}

#[path = "embed_fallback_tests.rs"]
mod embed_fallback_tests;
