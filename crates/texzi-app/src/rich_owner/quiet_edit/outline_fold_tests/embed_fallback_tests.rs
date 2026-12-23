use super::*;
#[test]
fn wiki_picture_svg_fits_list_and_split_and_never_rewrites_a_fallback() {
    use crate::rich_projection::markdown_wiki::{WikiDestination, WikiTarget};
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    let raw = "\u{feff}- ![[宽图.SVG]]\r\n\r\n[[宽图.SVG|普通链接]]\n\n![[nested-note.md]]\r\n\r\n![[bad.svg]]\n\nTail &amp;\r\n";
    let svg=br#"<svg width="1200" height="600" xmlns="http://www.w3.org/2000/svg"><rect width="1200" height="600" fill="red"/></svg>"#;
    let dir = east.parent().unwrap();
    fs::write(dir.join("宽图.SVG"), svg).unwrap();
    fs::write(dir.join("nested-note.md"), "![[nested-note.md]]").unwrap();
    fs::write(dir.join("bad.svg"), b"not an image").unwrap();
    FILES.with_borrow_mut(|paths| *paths = Some((east.clone(), west.clone())));
    LOADS.with_borrow_mut(Vec::clear);
    with_doc(raw, |m| {
        let state = m.sessions()[0].state();
        let items = image_positions(state.doc());
        assert_eq!(
            items.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
            ["![[宽图.SVG]]", "![[nested-note.md]]", "![[bad.svg]]"]
        );
        let p = Projection::parse(
            state.schema(),
            raw.trim_start_matches('\u{feff}').replace("\r\n", "\n"),
        )
        .unwrap();
        let link_at = p.rich_position(p.source.find("普通链接").unwrap()).unwrap();
        let (_, link) = p.wiki_at(state.doc(), link_at).unwrap();
        let WikiDestination::ExternalImage(path) = link.destination(Some(&east)).unwrap() else {
            panic!("expected a link")
        };
        assert_eq!(
            fs::canonicalize(path).unwrap(),
            fs::canonicalize(dir.join("宽图.SVG")).unwrap()
        );
        let bad = crate::i18n::format("image.missingEmbed", &[("name", &"![[bad.svg]]")]);
        let note = crate::i18n::format("image.linkEmbed", &[("name", &"![[nested-note.md]]")]);
        let mut loaded = None;
        for _ in 0..200 {
            m.settle();
            loaded = LOADS.with_borrow(|loads| {
                loads
                    .iter()
                    .find(|&&(id, w, h)| m.left(id) && (w, h) == (1200, 600))
                    .copied()
            });
            if loaded.is_some() && !m.named(&bad).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        assert_eq!(
            m.named(&bad).len(),
            1,
            "load={loaded:?} labels={:?}",
            m.labels
        );
        let (id, _, _) = loaded.expect("large left SVG was loaded");
        let mut widths = Vec::new();
        for total in [1080., 480., 1080.] {
            m.core.set_viewport(Size::new(px(total), px(600.)));
            m.settle();
            let pane = m.core.measure(m.named("fold-left")[0]).unwrap();
            let image = m.core.measure(id).unwrap();
            let size = image.frame.size;
            eprintln!("255 pane={:?} image={image:?}", pane.frame);
            assert!(
                image.page.x >= pane.page.x
                    && image.page.x + size.width <= pane.page.x + pane.frame.size.width + px(1.)
            );
            assert!(size.width > px(40.) && (size.width.0 - 2. * size.height.0).abs() <= 2.);
            widths.push(size.width);
        }
        assert!(widths[1] < widths[0] && widths[0] == widths[2]);
        assert!(m.action(|(_, g)| g[0].take_wiki_activation()).is_none());
        m.click(&note);
        let request = m.action(|(_, g)| g[0].take_wiki_activation()).unwrap();
        assert_eq!(request.link.authored(), "[[nested-note.md]]");
        assert_eq!(
            request.link.destination(Some(&east)),
            Ok(WikiDestination::File(
                fs::canonicalize(dir.join("nested-note.md")).unwrap()
            ))
        );
        assert!(m.action(|(_, g)| g[0].take_wiki_activation()).is_none());
        assert_eq!(m.save(), raw.as_bytes());
        let at = m.position("Tail") + 4;
        m.place(at, at);
        m.type_q();
        assert_eq!(m.save(), raw.replacen("Tail", "TailQ", 1).as_bytes());
        m.undo();
        assert_eq!(m.save(), raw.as_bytes());
        m.action(|(_, g)| g[0].shell_history(false).unwrap());
        let edited = raw.replacen("Tail", "TailQ", 1);
        assert_eq!(m.save(), edited.as_bytes());
        let expected = edited.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        m.action(move |(native, g)| {
            let caret = g[0].selection_view().snapshot().unwrap().selections.ranges;
            g[0].to_source();
            assert!(!g[0].rich_mode.get());
            assert_eq!(native.snapshot().unwrap().rope.to_string(), expected);
            g[0].to_rich();
            assert!(g[0].rich_mode.get());
            assert_eq!(
                g[0].selection_view().snapshot().unwrap().selections.ranges,
                caret
            );
            assert_eq!(image_positions(g[0].session().state().doc()), items);
        });
        assert_eq!(m.save(), edited.as_bytes());
    });
    assert_eq!(fs::read(dir.join("宽图.SVG")).unwrap(), svg);
    assert_eq!(fs::read(&west).unwrap(), RAW.as_bytes());
    fs::write(&east, raw).unwrap();
    FILES.with_borrow_mut(|paths| *paths = Some((west, east.clone())));
    // The same spelling in the other directory has no matching image.
    // Reopen that document in a new scope instead of touching source bytes.
    with_doc(raw, |m| {
        let label = crate::i18n::format("image.missingEmbed", &[("name", &"![[宽图.SVG]]")]);
        assert!(m.named(&label).into_iter().any(|id| m.left(id)));
        assert_eq!(m.save(), raw.as_bytes());
    });
}

#[test]
fn wiki_picture_preview_keeps_original_encoded_bytes_and_checks_link_targets() {
    use crate::rich_projection::markdown_wiki::{
        WikiDestination, WikiError, WikiIndex, WikiTarget,
    };
    use nsh_core::platform::clipboard::{decode_data_uri, image_size};
    // Synthetic 4x2 black JPEG and a one-pixel lossless WebP.
    const JPEG: &str = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAACAAQDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD8qqKKKAP/2Q==";
    const WEBP: &str = "data:image/webp;base64,UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==";
    let fixture = Fixture::new();
    let doc = fixture.0.join("east/article.md");
    let dir = doc.parent().unwrap();
    for (name, uri, dimensions) in [
        ("文档.JPG", JPEG, (4, 2)),
        ("test.webp", WEBP, (1, 1)),
        ("小.png", PNG16, (16, 16)),
    ] {
        let file = dir.join(name);
        let (mime, bytes) = decode_data_uri(uri).unwrap();
        assert_eq!(image_size(&bytes), Some(dimensions));
        fs::write(&file, &bytes).unwrap();
        let manager = crate::rich_projection::manager();
        let schema = manager.schema();
        wiki_images::bind(
            schema,
            std::sync::Arc::new(wiki_images::Scope::for_document(Some(doc.clone()))),
        );
        let p = Projection::parse(schema, format!("![[{name}]]")).unwrap();
        let (file_src, _) = wiki_images::asset(p.doc.child(0).child(0), Some(&doc)).unwrap();
        assert!(wiki_images::asset(p.doc.child(0).child(0), None).is_none());
        let src = file_src.load().unwrap();
        let (kind, actual) = decode_data_uri(&src).unwrap();
        assert_eq!(kind, mime);
        assert_eq!(actual, bytes);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        let plain = format!("[[./{name}]]");
        let index = WikiIndex::new(&plain);
        let link = &index.links()[0];
        assert!(matches!(
            link.destination(Some(&doc)),
            Ok(WikiDestination::ExternalImage(_))
        ));
        assert_eq!(link.destination(None), Err(WikiError::UnsavedDocument));
        fs::write(&file, b"not an image").unwrap();
        assert_eq!(
            link.destination(Some(&doc)),
            Err(WikiError::UnsupportedTarget)
        );
    }
}

#[test]
fn wiki_picture_uses_the_indented_text_column_with_workbench_styles() {
    let fixture = Fixture::new();
    let east = fixture.0.join("east/article.md");
    let west = fixture.0.join("west/article.md");
    let paragraph = "![[wide.svg]]\r\n";
    let list = "- ![[wide.svg]]\r\n";
    let svg=br#"<svg width="1200" height="600" xmlns="http://www.w3.org/2000/svg"><rect width="1200" height="600" fill="blue"/></svg>"#;
    for file in [&east, &west] {
        fs::write(file.parent().unwrap().join("wide.svg"), svg).unwrap();
    }
    fs::write(&west, paragraph).unwrap();
    FILES.with_borrow_mut(|paths| *paths = Some((east, west.clone())));
    LOADS.with_borrow_mut(Vec::clear);
    WORKBENCH_COLUMN.set(true);
    with_doc(list, |m| {
        for _ in 0..200 {
            m.settle();
            if LOADS.with_borrow(Vec::len) >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let ids = LOADS.with_borrow(Clone::clone);
        let mut prior = None;
        for total in [1080., 480., 1080.] {
            m.core.set_viewport(Size::new(px(total), px(600.)));
            m.settle();
            let mut widths = Vec::new();
            for (left, pane) in [(true, "fold-left"), (false, "fold-right")] {
                let &(id, 1200, 600) = ids.iter().find(|&&(id, _, _)| m.left(id) == left).unwrap()
                else {
                    panic!("unexpected intrinsic size")
                };
                let pane = m.core.measure(m.named(pane)[0]).unwrap();
                let image = m.core.measure(id).unwrap();
                let left_gap = image.page.x - pane.page.x;
                let right_gap = pane.frame.size.width - left_gap - image.frame.size.width;
                eprintln!(
                    "255 styled list={left} pane={pane:?} image={image:?} margins={left_gap:?}/{right_gap:?}"
                );
                assert!(left_gap >= px(if left { 37. } else { 15. }) && right_gap >= px(15.));
                assert!((image.frame.size.width.0 - 2. * image.frame.size.height.0).abs() <= 2.);
                assert!(image.frame.size.width > px(40.));
                widths.push(image.frame.size.width);
            }
            assert!(widths[0] + px(21.) <= widths[1]);
            if let Some(old) = prior {
                if total < 1000. {
                    assert!(widths[0] < old)
                } else {
                    assert_eq!(widths[0], old)
                }
            } else {
                prior = Some(widths[0]);
            }
        }
        assert_eq!(m.save(), list.as_bytes());
        assert_eq!(fs::read(&west).unwrap(), paragraph.as_bytes());
    });
    WORKBENCH_COLUMN.set(false);
}
