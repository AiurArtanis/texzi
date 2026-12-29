use super::*;

fn render(body: &str, dark: bool) -> Result<Diagram, Diagnostic> {
    Request::new(&format!("~~~Mermaid\n{body}\n~~~"), 3, 5, dark)?.render()
}

#[test]
fn authored_fence_and_result_identity_follow_exact_utf8_bytes() {
    for eol in ["\n", "\r\n"] {
        let input =
            "🙂\n\n~~~~Mermaid option\nflowchart TD\n  A-->B\n~~~~\n\n尾".replace('\n', eol);
        let begin = input.find("~~~~").unwrap();
        let end = input.rfind("~~~~").unwrap() + 4;
        let range = fence_at(&input, input.find('A').unwrap()).unwrap();
        assert_eq!(range, begin..end);
        let fence = &input[range.clone()];
        let request = Request::new(fence, begin, 7, false).unwrap();
        assert_eq!(request.source_range(), range);
        assert_eq!(
            &input[request.body_range()],
            "flowchart TD\n  A-->B\n".replace('\n', eol)
        );
        assert!(request.matches(fence, begin, 7, false));
        assert!(!request.matches(&fence.replace("B", "C"), begin, 7, false));
        assert!(!request.matches(fence, begin + 1, 7, false));
        assert!(!request.matches(fence, begin, 8, false));
        assert!(!request.matches(fence, begin, 7, true));
        assert!(fence_at(&input, 1).is_none());
        assert!(fence_at(&input, input.len()).is_none());
    }
    let ticks = "\u{60}".repeat(3);
    let code = format!("{ticks}mermaid\nmindmap\n  本文\n{ticks}");
    assert_eq!(fence_at(&code, 1), Some(0..code.len()));
    let literal = format!("{ticks}\u{60}md\n{code}\n{ticks}\u{60}");
    assert_eq!(fence_at(&literal, literal.find("mindmap").unwrap()), None);
    for (raw, reason) in [
        ("~~~mermaid\nmindmap\n~~", Diagnostic::Unclosed),
        ("~~~mermaid\n~~~\nextra", Diagnostic::Invalid),
        ("~~~mermaidx\n~~~", Diagnostic::NotMermaid),
        ("    ~~~mermaid\n~~~", Diagnostic::NotMermaid),
    ] {
        assert_eq!(Request::new(raw, 0, 0, false).err(), Some(reason));
    }
}

#[test]
fn three_languages_use_literal_themes_and_reject_active_and_oversized_inputs() {
    for (body, kind) in [
        (
            "graph TD\n A[中文长标签从这里开始] --> B[结果]",
            Kind::Flowchart,
        ),
        (
            "sequenceDiagram\n 用户->>服务: 中文长标签从这里开始",
            Kind::Sequence,
        ),
        ("mindmap\n  核心\n    中文长标签从这里开始", Kind::Mindmap),
    ] {
        let light = render(body, false).unwrap();
        let dark = render(body, true).unwrap();
        assert_ne!(light.svg, dark.svg);
        for d in [light, dark] {
            let svg = std::str::from_utf8(&d.svg).unwrap();
            assert_eq!(d.kind, kind);
            assert!(d.width > 0. && d.height > 0.);
            assert!(
                svg.contains("中文") && svg.contains("Microsoft YaHei UI") && !svg.contains("var("),
                "{svg}"
            );
        }
    }
    assert_eq!(
        render("erDiagram\n A ||--o{ B : connects", false).unwrap_err(),
        Diagnostic::Unsupported
    );
    for body in [
        "flowchart TD\n A[unfinished",
        "graph TD\n A[x(y)]",
        "sequenceDiagram\n participant",
        "mindmap\n  A\n  B",
    ] {
        assert_eq!(
            render(body, false).unwrap_err(),
            Diagnostic::Invalid,
            "{body}"
        );
    }
    assert_eq!(
        render("%%{init: {}}%%\ngraph LR\n A-->B", false).unwrap_err(),
        Diagnostic::Unsafe
    );
    let linked = render(
        "flowchart LR\n A-->B\n click A \"https://example.invalid\"",
        false,
    )
    .unwrap();
    let svg = std::str::from_utf8(&linked.svg).unwrap();
    assert!(!svg.contains("href=") && !svg.contains("example.invalid"));
    for dark in [false, true] {
        let colored = |color| {
            render(
                &format!("graph TD\n A:::demo\n classDef demo fill:#{color}"),
                dark,
            )
            .unwrap()
        };
        assert!(colored("123abc").svg == colored("fed421").svg);
    }
    assert_eq!(
        render(&"中".repeat(6000), false).unwrap_err(),
        Diagnostic::TooLarge
    );
    assert_eq!(
        render(&format!("graph LR\n{}", "A-->B\n".repeat(130)), false).unwrap_err(),
        Diagnostic::TooLarge
    );
    let a = Permit::acquire().unwrap();
    let b = Permit::acquire().unwrap();
    #[cfg(feature = "mermaid-offline")]
    assert_eq!(
        Request::new("~~~mermaid\npie\n \"One\" : 1\n~~~", 0, 0, false)
            .unwrap()
            .inspect_offline(),
        Err(Diagnostic::Busy)
    );
    assert_eq!(
        render("graph LR\n A-->B", false).unwrap_err(),
        Diagnostic::Busy
    );
    drop((a, b));
    assert!(render("graph LR\n A-->B", false).is_ok());
}

#[test]
fn preview_rejects_script_local_file_external_and_css_resources() {
    for inner in [
        r#"<a href="file:/x"/>"#,
        r#"<image href="data:image/png;base64,AA=="/>"#,
        "<script/>",
        r#"<path onclick="alert(1)"/>"#,
        "<foreignObject/>",
        r#"<circle style="fill:url(https://example.invalid)"/>"#,
        r#"<style>@import "a.css"</style>"#,
        r#"<use href="foo.svg#bar"/>"#,
        "<animateTransform/>",
        r#"<set attributeName="href"/>"#,
    ] {
        assert!(
            !is_static_svg(format!("<svg>{inner}</svg>").as_bytes()),
            "{inner}"
        );
    }
    assert!(is_static_svg(br##"<svg><use href="#shape"/></svg>"##));
}

#[test]
fn cache_key_includes_palette_and_exact_system_colors() {
    let fence = "~~~mermaid\n%% comment\nerDiagram\n A ||--o{ B : connects\n~~~";
    let theme = DiagramTheme::palette("indigo-sea", true);
    let req = Request::new(fence, 6, 9, theme).unwrap();
    assert_eq!(req.diagram_name(), Some("erDiagram"));
    assert!(req.matches(fence, 6, 9, theme));
    assert!(!req.matches(fence, 6, 9, true));
    assert!(!req.matches(fence, 6, 9, DiagramTheme::palette("indigo-sea", false)));
    assert_eq!(DiagramTheme::palette("other", true), true.into());
    let a = DiagramTheme::high_contrast(0, 0xffffff, 0xff0000);
    let b = DiagramTheme::high_contrast(0, 0xffffff, 0xffff00);
    let req = Request::new("~~~mermaid\nunknown-personal-title\n~~~", 0, 1, a).unwrap();
    assert_eq!(req.diagram_name(), None);
    assert!(!req.matches(&req.fence, 0, 1, b));
}
