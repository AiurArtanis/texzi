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
    let bytes = source
        .data
        .as_ref()
        .expect("a bounded encoded buffer")
        .bytes();
    // This platform helper actually decodes pixels through the Windows display
    // decoder. It does not read or write the system clipboard.
    assert_eq!(
        nsh_platform_windows::pasted_raster_mime(bytes),
        Some("image/png")
    );
    let (w, h) = nsh_core::platform::clipboard::image_size(bytes).unwrap();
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
            [Some(120.), None],
            "only positive standalone syntax becomes an image"
        );
        let text = state.doc().text_content();
        assert!(text.contains("![[missing.png]]") && text.contains("![[notes.pdf]]"));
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
        assert_eq!(items.len(), 2);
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
