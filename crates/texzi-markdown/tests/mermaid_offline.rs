use texzi_markdown::mermaid::{Diagnostic, Request};

fn context(groups: usize, systems: usize) -> String {
    let mut body =
        String::from("C4Context\nPerson(p, \"用户\")\nEnterprise_Boundary(org, \"组织\") {\n");
    for g in 0..groups {
        body += &format!("  System_Boundary(b{g}, \"分组{g}\") {{\n");
        for i in 0..systems {
            body += &format!("    System(s{g}_{i}, \"服务{g}_{i}\")\n");
        }
        body += "  }\n";
    }
    body += "}\n";
    for g in 0..groups {
        for i in 0..systems {
            body += &format!("Rel(p, s{g}_{i}, \"访问\")\n");
        }
    }
    body
}

fn request(body: &str, dark: bool) -> Request {
    Request::new(&format!("~~~mermaid\n{body}\n~~~"), 15, 8, dark).unwrap()
}

#[test]
fn six_families_render_with_the_same_guards_as_offline_inspection() {
    let small = context(2, 6);
    let large = context(8, 5);
    for (kind, expected_items, body) in [
        (
            "gantt",
            3,
            "gantt\n dateFormat YYYY-MM-DD\n section 准备\n  计划 :a, 2026-01-01, 1d\n  交付 :b, after a, 2d",
        ),
        (
            "class",
            5,
            "classDiagram\n class A {\n  +int id\n  +read()\n }\n A --> B : 读取",
        ),
        (
            "state",
            5,
            "stateDiagram-v2\n [*] --> A\n A --> B : 完成\n B --> [*]",
        ),
        ("pie", 2, "pie\n \"甲\" : 1\n \"乙\" : 3"),
        (
            "journey",
            6,
            "journey\n section 开始\n  读: 4: A\n section 结束\n  写: 5: B",
        ),
        // User, outer boundary and one boundary per group; one relation per service.
        ("c4", 2 + 2 + 2 * 12, small.as_str()),
        ("c4", 2 + 8 + 2 * 40, large.as_str()),
    ] {
        for dark in [false, true] {
            let req = request(body, dark);
            let preview = req.render().unwrap_or_else(|e| panic!("{kind}: {e:?}"));
            assert_eq!(format!("{:?}", preview.kind).to_lowercase(), kind);
            assert!(preview.width > 0. && preview.height > 0. && expected_items > 0);
            assert!(texzi_markdown::mermaid::is_static_svg(&preview.svg));
            assert!(req.matches(&format!("~~~mermaid\n{body}\n~~~"), 15, 8, dark));
            #[cfg(feature = "mermaid-offline")]
            {
                let report = req
                    .inspect_offline()
                    .unwrap_or_else(|e| panic!("{kind}: {e:?}"));
                assert_eq!(report.kind, kind);
                assert!(report.width > 0. && report.height > 0. && report.svg_bytes > 0);
                assert_eq!(report.structural_items, expected_items);
                assert!(report.scene_items >= expected_items);
                assert!(req.matches(&format!("~~~mermaid\n{body}\n~~~"), 15, 8, dark));
                assert_eq!(preview.width, report.width as f32);
                assert_eq!(preview.height, report.height as f32);
                eprintln!("{dark} {report:?}");
            }
        }
    }
}

#[test]
fn offline_limits_apply_before_and_after_expansion() {
    use Diagnostic::*;
    for (body, why) in [
        ("pie\n \"负数\" : -1".into(), Invalid),
        ("%%{init: {}}%%\njourney".into(), Unsafe),
        ("gantt\n  task :a, 2026-01-01, 99999d".into(), TooLarge),
        (format!("journey\n  读: 5: {}", "A,".repeat(129)), TooLarge),
        (
            format!("C4Context\n{}", "Boundary(x, \"层\") {\n".repeat(17)),
            TooLarge,
        ),
        (format!("pie\n{}", "\"甲\" : 1\n".repeat(128)), TooLarge),
        // Fifty independent relations expand to 100 classes and 50 edges.
        (
            format!(
                "classDiagram\n{}",
                (0..50)
                    .map(|n| format!("A{n} --> B{n}\n"))
                    .collect::<String>()
            ),
            TooLarge,
        ),
        ("graph LR\nA-->B".into(), Unsupported),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places".into(),
            Unsupported,
        ),
    ] {
        let req = request(&body, false);
        if !body.starts_with("graph") {
            assert_eq!(req.render().unwrap_err(), why);
        }
        #[cfg(feature = "mermaid-offline")]
        assert_eq!(req.inspect_offline().unwrap_err(), why);
    }
}
