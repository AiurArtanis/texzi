//! Same authored input goes through the real fence, parser, layout and static writer.
use texzi_markdown::mermaid::{Diagnostic, Kind, Request, fence_at, is_static_svg};

fn render(body: &str, dark: bool) -> Result<Vec<u8>, Diagnostic> {
    let source = format!("~~~mermaid\n{body}\n~~~");
    let preview = Request::new(&source, 0, 1, dark)?.render()?;
    assert_eq!(preview.kind, Kind::Flowchart);
    assert!(is_static_svg(&preview.svg));
    Ok(preview.svg.to_vec())
}

#[test]
fn comments_spacing_and_quoted_semicolons_do_not_spend_statements() {
    for dark in [false, true] {
        let original = render("graph LR\nA-->B", dark).unwrap();
        for (label, input) in [
            ("cut126", format!("graph LR\nA-->B{}", "\n%% a".repeat(126))),
            ("cut127", format!("graph LR\nA-->B{}", "\n%% a".repeat(127))),
            ("gap127", format!("graph LR\n{}A-->B", "\n".repeat(127))),
            (
                "crlf",
                format!("graph LR\r\nA-->B{}", "\r\n  %% 注释".repeat(127)),
            ),
            (
                "comment",
                format!("graph LR\nA-->B\n%% {}", ";".repeat(127)),
            ),
            ("trailing", format!("graph LR;A-->B{}", ";".repeat(127))),
        ] {
            let doc = format!(
                "{ticks}mermaid\n{input}\n{ticks}\n\nKEEP __tail__  \n",
                ticks = "\u{60}".repeat(3)
            );
            if let Some(bytes) = match label {
                "cut126" => Some(677),
                "cut127" => Some(682),
                "gap127" => Some(174),
                _ => None,
            } {
                assert_eq!(doc.len(), bytes);
            }
            let range = fence_at(&doc, doc.find("graph").unwrap()).unwrap();
            let request = Request::new(&doc[range.clone()], 0, 1, dark).unwrap();
            let actual = request
                .render()
                .unwrap_or_else(|why| panic!("{label}: {why:?}"));
            assert!(actual.svg.as_ref() == original, "{label}");
            assert!(request.matches(&doc[range], 0, 1, dark));
        }
        let text = format!("graph LR\nA[\"{}\"]-->B", ";".repeat(127));
        assert!(render(&text, dark).is_ok());
    }
    let line = (0..12)
        .map(|n| format!("a{n}"))
        .collect::<Vec<_>>()
        .join(" & ");
    let targets = line.replace('a', "b");
    for body in [
        format!("graph LR\n{}", "A-->B;".repeat(128)),
        format!("graph LR\n{line} --> {targets}"),
        format!("graph LR\n{}", "A-->".repeat(129) + "B"),
        format!("graph LR\nA-->B\n{}", "%% a\n".repeat(3300)),
    ] {
        assert_eq!(render(&body, false).unwrap_err(), Diagnostic::TooLarge);
    }
}

#[test]
fn long_original_is_parsed_without_rewriting_invalid_labels() {
    let mut content = String::from("graph TD\n");
    for i in 0..11 {
        content += &format!("%% 组 {i}\n\nsubgraph S{i} [\"服务({i})\"]\n");
        for j in 0..5 {
            content += &format!("A{i}_{j}[\"中文(x)\"] --> A{i}_{}\n", j + 1);
        }
        content += "end\n\n%% 连线\n\n";
        if i != 0 {
            content += &format!("A{}_5 --> A{i}_0;\n", i - 1);
        }
    }
    content += "\n%% 保留\nA10_5 --> B(\"(x)y\")\n";
    assert_eq!(content.lines().count(), 146);
    let compact = content
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .collect::<Vec<_>>()
        .join("\n");
    for dark in [false, true] {
        let clean = render(&compact, dark).unwrap();
        for eol in ["\n", "\r\n"] {
            let fence = format!("~~~mermaid\n{content}~~~").replace('\n', eol);
            let doc = format!("前🙂{eol}{eol}{fence}{eol}{eol}KEEP  {eol}");
            let range = fence_at(&doc, doc.find("graph").unwrap()).unwrap();
            assert_eq!(&doc[range.clone()], fence);
            let req = Request::new(&fence, range.start, 7, dark).unwrap();
            assert!(req.render().unwrap().svg.as_ref() == clean);
            assert!(req.matches(&fence, range.start, 7, dark));
            assert_eq!(&doc[req.body_range()], content.replace('\n', eol));
        }
        for value in ["中文(x)", "服务(0)", "(x)y"] {
            let invalid = content.replacen(&format!("\"{value}\""), value, 1);
            assert_eq!(
                render(&invalid, dark).unwrap_err(),
                Diagnostic::Invalid,
                "{value}"
            );
        }
    }
    assert!(fence_at("~~~ad-code\ngraph TD\nA-->B\n~~~", 13).is_none());
}
