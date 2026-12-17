use super::*;
use nsh_base::editor::{EditorCommand, EditorPosition, EditorRange};

#[test]
fn tab_display_width_reflows_open_source_without_editing_or_changing_indent() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "\tA\r\n\t\tB\r\n    C\r\n \tD\r\nE";
    let file = FixtureFile::new(original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let sibling = observe(&mut mounted, {
        let shell = shell.clone();
        let doc = doc.clone();
        move || shell.mount_split(&doc, false).unwrap()
    });
    mounted.pump();
    let change_width = |mounted: &mut Mounted, width: u32| {
        let before = doc.source.snapshot().unwrap();
        let dirty = doc.source.is_dirty().unwrap();
        let depths = history(&doc);
        let apply = shell.clone();
        observe(mounted, move || {
            assert!(apply.settings.apply(
                crate::settings::TAB_DISPLAY_WIDTH,
                None,
                Some(serde_json::json!(width))
            ))
        });
        mounted.pump();
        for target in [doc.clone(), sibling.clone()] {
            observe(mounted, move || {
                let api = target.reference.api::<EditorApi>().unwrap();
                let span = |row, col| {
                    api.range_bounds(EditorRange::new(
                        EditorPosition::new(row, 0),
                        EditorPosition::new(row, col),
                    ))[0]
                        .bounds
                        .size
                        .width
                        .0
                };
                let space = span(2, 1);
                assert!(space > 0.);
                for (row, chars, columns) in [
                    (0, 1, width),
                    (1, 2, 2 * width),
                    (2, 4, 4),
                    (3, 2, width.max(2)),
                ] {
                    assert!(
                        (span(row, chars) - space * columns as f32).abs() < 0.1,
                        "row {row} width {width}"
                    );
                }
            });
        }
        let after = doc.source.snapshot().unwrap();
        assert_eq!(before.revision, after.revision);
        assert_eq!(before.selections.ranges, after.selections.ranges);
        assert_eq!(before.rope.to_string(), after.rope.to_string());
        assert_eq!(history(&doc), depths);
        assert_eq!(doc.source.is_dirty().unwrap(), dirty);
        assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
    };
    for width in [4, 2, 1, 4, 1] {
        change_width(&mut mounted, width);
    }
    let target = doc.clone();
    observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.go_to_line(4);
        api.run(EditorCommand::Indent);
    });
    mounted.pump();
    assert_eq!(history(&doc), (1, 0));
    assert!(doc.source.is_dirty().unwrap());
    for width in [2, 1, 4] {
        change_width(&mut mounted, width);
    }
    let changed = original.replace('E', "    E");
    save(&mut mounted, &shell, &doc, &file.0, &changed);
    drop(mounted);
    let (mut reopened, _, doc) = mount(&file.0, &runtime);
    assert_eq!(history(&doc), (0, 0));
    assert_eq!(body_bytes(&mut reopened, &doc), changed.as_bytes());
}
