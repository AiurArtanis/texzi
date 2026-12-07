use super::*;

impl Workpad {
    fn select_source(&mut self, from: usize, to: usize) {
        let (a, h) = self.owner(move |s, _, g| {
            let state = g.session().state();
            let map =
                Projection::parse(state.schema(), s.snapshot().unwrap().rope.to_string()).unwrap();
            let offset = |byte| {
                map.rich_position(byte).unwrap_or_else(|| {
                    let shown: Vec<_> = map
                        .blocks
                        .iter()
                        .map(|b| (b.source.clone(), b.node.text_content()))
                        .collect();
                    panic!("no exact mapping for source byte {byte}; blocks {shown:?}");
                })
            };
            (offset(from), offset(to))
        });
        self.select(a, h);
    }
}

fn mapped_edit(id: &str, marked: &str, key: &str, insert: &str, expected: &str) {
    let a = marked.find('‹').unwrap();
    let no_start = marked.replacen('‹', "", 1);
    let h = no_start.find('›').unwrap();
    let raw = no_start.replacen('›', "", 1);
    let mut pad = Workpad::new(&raw);
    pad.select_source(a, h);
    let before = pad.sample(id);
    assert_eq!(before.history, (0, 0), "{id}");
    assert!(!before.dirty, "{id}");
    match key {
        "type" => pad.type_chars(insert),
        "paste" => pad.paste(insert),
        other => pad.key(other),
    }
    let after = pad.sample(id);
    assert!(after.guard.is_empty(), "{id}: {}", after.guard);
    assert_eq!(pad.save_and_reopen(), expected.as_bytes(), "{id}");
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    let undo = pad.sample("undo");
    assert_eq!(undo.source_selection, before.source_selection, "{id}");
    assert_eq!(pad.save_and_reopen(), raw.as_bytes(), "{id}");
}

// The markers delimit a source range and never enter the document.
macro_rules! case {
    ($name:ident, $marked:literal, $key:literal, $insert:literal, $expected:literal) => {
        #[test]
        fn $name() {
            mapped_edit(stringify!($name), $marked, $key, $insert, $expected);
        }
    };
}

case!(
    e03,
    "A &amp; B ‹&#32;› C &nbsp; D",
    "delete",
    "",
    "A &amp; B  C &nbsp; D"
);
case!(
    e04,
    "\\*literal\\* ‹x›  \n后\\\n续",
    "paste",
    "字",
    "\\*literal\\* 字  \n后\\\n续"
);
case!(
    i02,
    "**前** `` 代‹›码`块 ``[后](local)",
    "type",
    "间",
    "**前** `` 代间码`块 ``[后](local)"
);
case!(
    i04,
    "[猫](https://local/(id)) **粗‹›体** ![图](x.png)",
    "type",
    "字",
    "[猫](https://local/(id)) **粗字体** ![图](x.png)"
);
case!(p01, "前‹›文\n\n末", "enter", "", "前\n\n文\n\n末");
case!(
    l01,
    "+ [x] 完\n+ [ ] 次‹›项",
    "type",
    "新",
    "+ [x] 完\n+ [ ] 次新项"
);
case!(
    q01,
    "> > 双‹›层\n\n尾 &amp;",
    "type",
    "引",
    "> > 双引层\n\n尾 &amp;"
);
case!(
    c01,
    "  ~~~~Rust Info\n  ab‹›c\n  ~~~~\n\n后",
    "type",
    "X",
    "  ~~~~Rust Info\n  abXc\n  ~~~~\n\n后"
);
case!(
    t01,
    "| A | B |\n| --- | --- |\n| 一‹›\\|二 |",
    "type",
    "甲",
    "| A | B |\n| --- | --- |\n| 一甲\\|二 |"
);
case!(
    c01_indented_content,
    "前\n\n  ```Rust Meta\n  abc\n    ab‹›c\n  ```\n\n尾",
    "type",
    "X",
    "前\n\n  ```Rust Meta\n  abc\n    abXc\n  ```\n\n尾"
);
case!(
    c01_trailing_indent,
    "  ~~~Rust Meta\n  a‹›bc\n  \n  ~~~",
    "type",
    "X",
    "  ~~~Rust Meta\n  aXbc\n  \n  ~~~"
);
case!(
    c01_trailing_authored_indent,
    "  ~~~Rust Meta\n  a‹›bc\n    \n  ~~~",
    "type",
    "X",
    "  ~~~Rust Meta\n  aXbc\n    \n  ~~~"
);
case!(
    c01_leading_code_space,
    "  ~~~Rust Meta\n‹›abc\n  ~~~",
    "type",
    " ",
    "  ~~~Rust Meta\n   abc\n  ~~~"
);
case!(
    c01_leading_code_tab,
    "  ~~~Rust Meta\n‹›abc\n  ~~~",
    "paste",
    "\t",
    "  ~~~Rust Meta\n  \tabc\n  ~~~"
);
case!(
    h03_adjacent_emphasis,
    "# &amp;*甲*\n\n## *‹›乙*二",
    "backspace",
    "",
    "# &amp;*甲乙*二"
);
case!(
    h03_distinct_marks,
    "# &amp;*甲*\n\n## `‹›乙`二",
    "backspace",
    "",
    "# &amp;*甲*`乙`二"
);

#[test]
fn n01_opaque_mixed_list_keeps_its_local_editor_and_bytes() {
    let unsupported = "+ <custom>次项</custom>";
    let raw = "+ [x] 完\n+ <custom>次项</custom>";
    let mut pad = Workpad::new(raw);
    let initial = pad.sample("opaque import");
    assert_eq!(
        initial.blocks,
        [
            ("taskList".to_owned(), "完".to_owned()),
            ("codeBlock".to_owned(), unsupported.to_owned()),
        ]
    );
    pad.select_source(raw.find('次').unwrap(), raw.find('次').unwrap());
    let selected = pad.sample("opaque selection");
    assert!(selected.guard.is_empty() && !selected.dirty);
    pad.paste("新");
    let refused = pad.sample("inline edit in opaque block");
    assert!(refused.guard.contains("编辑源码"));
    assert_eq!(refused.raw, raw);
    assert_eq!(refused.revision, selected.revision);
    assert_eq!(refused.history, (0, 0));
    pad.owner(move |source, _, gate| {
        let actions = gate.raw_blocks();
        let [action] = actions.as_slice() else {
            panic!("expected the unsupported list span's source editor");
        };
        assert_eq!(&raw[action.source.clone()], unsupported);
        gate.edit_raw_block(action).unwrap();
        assert!(!gate.rich_mode.get());
        assert_eq!(
            source.snapshot().unwrap().selections.ranges,
            [(action.source.start, action.source.end)]
        );
    });
    assert_eq!(pad.save_and_reopen(), raw.as_bytes());
}

#[test]
fn n01_supported_mixed_list_edits_preserve_both_authored_markers() {
    for (selected, expected) in [
        ("+ [x] ‹›完\n+ 次项", "+ [x] 新完\n+ 次项"),
        ("+ [x] 完\n+ 次‹›项", "+ [x] 完\n+ 次新项"),
    ] {
        mapped_edit("editable mixed list", selected, "type", "新", expected);
    }
}
case!(k01, "前 ‹word› 后", "backspace", "", "前  后");
case!(u01, "A👩‍💻‹›B e\u{301}", "backspace", "", "AB e\u{301}");
