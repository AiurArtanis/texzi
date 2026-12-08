use super::*;

fn last_marks(mounted: &mut Mounted, doc: &Rc<Document>, skip: usize) -> Vec<(u32, u32)> {
    let doc = doc.clone();
    observe(mounted, move || {
        let (count, marks) = doc.gate.source_line_marks();
        assert_eq!(count as usize, marks.len());
        marks
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(index, mark)| ((index + 1) as u32, mark.line))
            .collect()
    })
}

#[test]
fn heading_enter_has_one_rich_row_per_key_and_keeps_physical_goto_in_the_other_group() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let prefix = "- item\n".repeat(224);
    let heading = format!("{prefix}### Heading");
    let tail = "Neighbor &amp; final";
    let raw = format!("{heading}\n\n{tail}");
    let original = raw.replace('\n', "\r\n");
    let file = FixtureFile::new(&original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    jump(&mut mounted, &doc, "225:12", heading.len());
    assert_eq!(
        last_marks(&mut mounted, &doc, 224),
        [(225, 225), (226, 227)]
    );

    let changed = format!("{heading}{}{tail}", "\n".repeat(8));
    for n in 1..=3 {
        mounted.key_in("enter", true);
        let pairs: Vec<_> = (0..=n + 1).map(|i| (225 + i, 225 + 2 * i)).collect();
        assert_eq!(last_marks(&mut mounted, &doc, 224), pairs);
        assert_eq!(history(&doc), (n as usize, 0));
    }
    save(
        &mut mounted,
        &shell,
        &doc,
        &file.0,
        &changed.replace('\n', "\r\n"),
    );
    for _ in 0..3 {
        mounted.key_in("ctrl+z", true);
    }
    save(&mut mounted, &shell, &doc, &file.0, &original);
    assert_eq!(
        last_marks(&mut mounted, &doc, 224),
        [(225, 225), (226, 227)]
    );
    for _ in 0..3 {
        mounted.key_in("ctrl+y", true);
    }
    save(
        &mut mounted,
        &shell,
        &doc,
        &file.0,
        &changed.replace('\n', "\r\n"),
    );
    drop(mounted);

    let (mut mounted, shell, left) = mount(&file.0, &runtime);
    jump(&mut mounted, &left, "225:12", heading.len());
    let expected = [(225, 225), (226, 227), (227, 229), (228, 231), (229, 233)];
    assert_eq!(last_marks(&mut mounted, &left, 224), expected);

    let active = shell.clone();
    let first = left.clone();
    let right = observe(&mut mounted, move || {
        let right = active.mount_split(&first, false).unwrap();
        active.focus_group(2);
        right
    });
    mounted.pump();
    mounted.key_in("ctrl+g", true);
    mounted.input_event(EventKind::SubmitEditing, "233:1");
    assert_eq!(
        right.source.snapshot().unwrap().selections.ranges,
        [(changed.find(tail).unwrap(), changed.find(tail).unwrap())]
    );
    assert_eq!(last_marks(&mut mounted, &left, 224), expected);
    assert_caret(&mut mounted, &left, heading.len(), &["doc", "heading"]);
    assert_eq!(history(&left), (0, 0));
    assert_eq!(
        fs::read(file.0.as_path()).unwrap(),
        changed.replace('\n', "\r\n").as_bytes()
    );
}
