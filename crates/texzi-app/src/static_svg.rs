//! Background-only preview entry. Keep the platform's font handling and layer
//! budgets. Never hand the source to a browser, a path resolver or a network API.
pub(crate) fn rasterize(bytes: &[u8], max_px: u32) -> Result<nsh_core::svg::Raster, String> {
    if max_px == 0 || !texzi_markdown::mermaid::is_static_svg(bytes) {
        return Err("unsupported static SVG".into());
    }
    nsh_core::svg::rasterize(bytes, max_px).map_err(|_| "invalid static SVG".into())
}

#[cfg(test)]
mod tests {
    use super::rasterize;
    use texzi_markdown::mermaid::Request;

    #[test]
    fn preview_rasterizer_draws_text_and_local_paint_but_never_external_content() {
        let local = br##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32">
           <defs><linearGradient id="g"><stop stop-color="red"/></linearGradient></defs>
           <rect width="64" height="32" fill="url(#g)"/></svg>"##;
        let pix = rasterize(local, 96).unwrap();
        assert_eq!((pix.width, pix.height), (96, 48));
        assert_eq!(&pix.pixels[0..4], &[255, 0, 0, 255]);
        let text = |han: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="48"><text x="4" y="35" font-family="Microsoft YaHei UI, Microsoft YaHei, sans-serif" font-size="32">{han}</text></svg>"#
            )
        };
        let a = rasterize(text("中").as_bytes(), 160).unwrap();
        let b = rasterize(text("文").as_bytes(), 160).unwrap();
        assert!(a.pixels.chunks_exact(4).any(|p| p[3] > 0));
        assert_ne!(a.pixels, b.pixels, "distinct glyphs, not identical tofu");
        for bad in [
            r#"<image href="https://example.invalid/a"/>"#,
            "<script/>",
            "<set/>",
        ] {
            assert!(rasterize(format!("<svg>{bad}</svg>").as_bytes(), 96).is_err());
        }
    }

    #[test]
    fn preview_diagrams_draw_distinct_chinese_labels_at_multiple_scales() {
        for example in [
            "flowchart LR\n A[中文长标签测试字甲] --> B[下游]",
            "sequenceDiagram\n 用户->>服务: 中文长标签测试字甲",
            "mindmap\n  根节点\n    中文长标签测试字甲",
        ] {
            for dark in [false, true] {
                let render = |src: &str| {
                    Request::new(&format!("~~~mermaid\n{src}\n~~~"), 9, 1, dark)
                        .unwrap()
                        .render()
                        .unwrap()
                };
                let a = render(example);
                let b = render(&example.replace('甲', "乙"));
                for side in [320, 400, 480, 640] {
                    let left = rasterize(&a.svg, side).unwrap();
                    let right = rasterize(&b.svg, side).unwrap();
                    assert_eq!(left.width.max(left.height), side);
                    assert_eq!((left.width, left.height), (right.width, right.height));
                    assert_ne!(left.pixels, right.pixels, "{example} {dark} {side}");
                }
            }
        }
    }
}
