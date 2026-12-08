use super::*;

fn assert_painted_marks(view: &Mounted, expected: &[(u32, u32)]) {
    let actual = view
        .gutter_descriptions
        .iter()
        .filter_map(|(id, description)| {
            let frame = view.core.measure(*id)?.frame;
            (frame.size.width > px(0.0) && frame.size.height > px(0.0))
                .then(|| (view.drawn_text[id].clone(), description.clone()))
        })
        .collect::<BTreeSet<_>>();
    let wanted = expected
        .iter()
        .map(|(block, source)| {
            (
                block.to_string(),
                format!("富文第 {block} 行，源码第 {source} 行"),
            )
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, wanted);
}

#[test]
fn heading_enter_draws_block_numbers_with_source_labels_and_keeps_the_next_fold_number() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "# A\n\nchild\n\n# B\n\nend";
    let file = FixtureFile::new(original);
    let (mut mounted, _, doc) = mount(&file.0, &runtime);
    jump(&mut mounted, &doc, "1:4", 3);
    assert_painted_marks(&mounted, &[(1, 1), (2, 3), (3, 5), (4, 7)]);
    mounted.key_in("enter", true);
    mounted.key_in("enter", true);
    let expanded = [(1, 1), (2, 3), (3, 5), (4, 7), (5, 9), (6, 11)];
    assert_painted_marks(&mounted, &expanded);
    mounted.click("折叠正文 · A");
    assert_painted_marks(&mounted, &[(1, 1), (5, 9), (6, 11)]);
    mounted.click("展开正文 · A");
    assert_painted_marks(&mounted, &expanded);
    assert_eq!(history(&doc), (2, 0));
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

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
