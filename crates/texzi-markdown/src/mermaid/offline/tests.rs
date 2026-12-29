use super::*;
use crate::mermaid::{budget, is_static_svg, layout, parse};
use limu::roles::{c4, class, gantt, journey, state};

fn inspect(body: &str, check: impl Fn(&Scene, &str)) {
    for dark in [false, true] {
        let request = Request::new(&format!("~~~mermaid\n{body}\n~~~"), 0, 5, dark).unwrap();
        let body = &request.fence[request.body.clone()];
        let (report, scene, svg) = request
            .offline_output(budget::preflight(body).unwrap(), body)
            .unwrap();
        assert_eq!((report.width, report.height), (scene.width, scene.height));
        assert_eq!(report.scene_items, scene.items.len());
        assert_eq!(report.svg_bytes, svg.len());
        assert!(is_static_svg(svg.as_bytes()));
        assert!(!svg.contains("example.invalid"));
        check(&scene, &svg);
    }
}

fn count(scene: &Scene, role: &str) -> usize {
    scene
        .items
        .iter()
        .filter(|i| i.role.as_str() == role)
        .count()
}

#[test]
fn offline_work_caps_are_independent_of_syntax_and_physical_line_count() {
    use Diagnostic::TooLarge;
    use DiagramType::*;

    assert_eq!(input_budget(Gantt, "a: 1000w\nb: 3000d"), Ok(()));
    assert_eq!(input_budget(Gantt, "a: 1000w\nb: 3001d"), Err(TooLarge));
    assert_eq!(
        input_budget(C4, &format!("Person(p, \"{}\")", "{".repeat(30))),
        Ok(())
    );
    assert_eq!(
        input_budget(State, &"state A {\n".repeat(17)),
        Err(TooLarge)
    );
    let mut scene = layout(&parse("pie\n \"A\" : 1").unwrap()).unwrap();
    scene.width = 4000.;
    scene.height = 3000.;
    assert_eq!(scene_budget(Pie, &scene), Ok(1));
    scene.height += 0.1;
    assert_eq!(scene_budget(Pie, &scene), Err(TooLarge));
}

#[test]
fn verified_output_contains_the_scheduled_tasks_members_and_transitions() {
    inspect(
        "gantt\n dateFormat YYYY-MM-DD\n  开始 :a, 2026-01-01, 1d\n  结束 :b, after a, 2d",
        |scene, svg| {
            let task = |id| {
                scene
                    .items
                    .iter()
                    .find(|item| {
                        item.role.as_str() == gantt::TASK && item.id.as_deref() == Some(id)
                    })
                    .unwrap()
            };
            let (a, b) = (task("a"), task("b"));
            assert!(a.bounds.w > 0. && b.bounds.w > a.bounds.w && b.bounds.x > a.bounds.x);
            assert!(!b.tags.iter().any(|t| t == "unscheduled"));
            assert!(svg.contains("开始") && svg.contains("结束"));
        },
    );
    inspect(
        "classDiagram\n class A {\n  +int id\n  +read()\n }\n A --> B : 读取\n link A \"https://example.invalid/data\"",
        |scene, svg| {
            assert!(
                scene
                    .items
                    .iter()
                    .all(|item| item.link.is_none() && item.picture.is_none())
            );
            assert_eq!(count(scene, class::CLASS), 2);
            for role in [class::ATTRIBUTE, class::METHOD, class::RELATION] {
                assert_eq!(count(scene, role), 1, "{role}");
            }
            assert!(svg.contains("read") && svg.contains("读取"));
        },
    );
    inspect(
        "stateDiagram-v2\n [*] --> A\n A --> B : 完成\n B --> [*]",
        |scene, svg| {
            assert_eq!(count(scene, state::STATE), 2);
            assert_eq!(count(scene, state::TRANSITION), 3);
            assert!(svg.contains("完成"));
        },
    );
}

#[test]
fn verified_output_contains_shares_groups_boundaries_and_links_without_actions() {
    inspect("pie\n \"甲\" : 1\n \"乙\" : 3", |_, svg| {
        assert!(svg.contains("25%") && svg.contains("75%"));
        assert!(svg.contains('甲') && svg.contains('乙'));
    });
    inspect(
        "journey\n section 开始\n  读: 4: A\n section 结束\n  写: 5: B",
        |scene, svg| {
            assert_eq!(count(scene, journey::TASK), 2);
            assert_eq!(count(scene, journey::SECTION), 2);
            assert!(svg.contains("开始") && svg.contains("结束"));
        },
    );
    inspect(
        "C4Context\nPerson(p,\"用户\")\nEnterprise_Boundary(a,\"组织\") {\nSystem_Boundary(b,\"分组\") {\nSystem(s,\"服务\")\n}\n}\nRel(p,s,\"访问\")",
        |scene, svg| {
            assert_eq!(count(scene, c4::ELEMENT), 2);
            assert_eq!(count(scene, c4::BOUNDARY), 2);
            assert_eq!(count(scene, c4::REL), 1);
            assert!(svg.contains("组织") && svg.contains("分组") && svg.contains("访问"));
        },
    );
}
