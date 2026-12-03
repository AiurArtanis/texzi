use super::*;
use serde_json::{Value, json};

pub(crate) fn action(g: &ModeGate, args: &Value) {
    if let Some(index) = args["click"].as_u64() {
        let state = g.session().state();
        let pos = (0..state.doc().content().size())
            .filter(|p| {
                state
                    .doc()
                    .node_at(*p)
                    .is_some_and(|n| n.ty().name() == projection::NODE)
            })
            .nth(index as usize)
            .expect("mounted equation");
        let event = ClickEvent::default();
        let hits: Vec<_> = state
            .plugins()
            .iter()
            .filter_map(|p| {
                p.completed_click_target(&state, pos, &event, &|from, to| {
                    from == pos && to == pos + 1
                })
                .map(|r| (p, r))
            })
            .collect();
        assert_eq!(hits.len(), 1);
        let mut readonly = event.clone();
        readonly.read_only = true;
        assert!(
            hits[0]
                .0
                .completed_click_target(&state, pos, &readonly, &|_, _| true)
                .is_none()
        );
        assert!(
            hits[0]
                .0
                .completed_click_target(&state, pos, &event, &|_, _| false)
                .is_none()
        );
        assert!(
            hits[0]
                .0
                .handle_completed_click(&state, hits[0].1.clone(), &mut |_| panic!(
                    "unexpected host dispatch"
                ))
        );
        let form = g.equation_editor().expect("field visible");
        assert_eq!(form.latex, args["latex"].as_str().unwrap());
        assert_eq!(form.block, args["block"] == true);
    } else if let Some(value) = args["set"].as_str() {
        let form = g.equation_editor().expect("current field");
        let result = g.update_equation(form.token, value);
        if args["reject"] == true {
            assert!(result.is_err());
        } else {
            result.unwrap();
            assert_eq!(g.equation_editor().unwrap().latex, value);
        }
    } else if let Some(expected) = args["undoDepth"].as_u64() {
        let owner = g.active.borrow().clone().unwrap();
        assert_eq!(
            owner.native.inspect(|store, view| store
                .history_depth(store.view(view).unwrap().doc)
                .unwrap()
                .0),
            expected as usize
        );
    } else if args["staleAfterReopen"] == true {
        let stale = g.equation_editor().unwrap().token;
        g.open_equation_at(g.session().state().selection().from())
            .unwrap();
        let active = g.equation_editor().unwrap();
        assert_ne!(stale, active.token);
        assert!(g.update_equation(stale, "late").is_err());
        assert!(!g.dismiss_equation(stale));
        assert_eq!(Some(active), g.equation_editor());
    } else if let Some(count) = args["count"].as_u64() {
        let s = g.session().state();
        let mut found = 0;
        s.doc().descendants(&mut |n, _, _, _| {
            if n.ty().name() == projection::NODE {
                found += 1
            }
            true
        });
        assert_eq!(found, count);
    } else if args["dismiss"] == true {
        let field = g.equation_editor().unwrap();
        let sel = g.session().state().selection().clone();
        let before = g
            .active
            .borrow()
            .clone()
            .unwrap()
            .native
            .snapshot()
            .unwrap();
        assert!(g.dismiss_equation(field.token));
        assert!(!g.dismiss_equation(field.token));
        assert_eq!(&sel, g.session().state().selection());
        assert_eq!(
            before.revision,
            g.active
                .borrow()
                .clone()
                .unwrap()
                .native
                .snapshot()
                .unwrap()
                .revision
        );
        assert!(g.equation_editor().is_none());
    } else if args["close"] == true {
        let token = g.equation_editor().unwrap().token;
        g.close_equation(token, true).unwrap();
        assert!(g.equation_editor().is_none());
        assert!(g.update_equation(token, "late").is_err());
    }
}

#[test]
fn click_change_and_escape_roundtrip_two_formulas() {
    let case = json!({"id":"equation-click-field","source":"|prefix **A** $x$ and $$ y $$ [link](./a%20b \"link\") &amp;.\n\n<div>opaque</div>\n","steps":[{"equation":{"click":1,"latex":"y"}},{"equation":{"set":"y^2"},"ownUndo":true},{"equation":{"set":"a$b$$c","reject":true}},{"equation":{"close":true}}],"final":"prefix **A** $x$ and $$ y^2 $$ [link](./a%20b \"link\") &amp;.\n\n<div>opaque</div>\n","requiresEdit":true});
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_case(&case, eol)
    }
}

#[test]
fn display_body_preserves_individual_endings() {
    let case = json!({"id":"equation-display-field","source":"|lead\n\n$$\na\nb\n$$\n\nfoot[^x]\n\n[^x]: verbatim\n","originalDisk":"lead\r\n\r\n$$\r\na\nb\r$$\r\n\nfoot[^x]\r\n\r\n[^x]: verbatim\n","steps":[{"equation":{"click":0,"latex":"a\nb","block":true}},{"equation":{"set":"a\nz"},"ownUndo":true},{"equation":{"close":true}}],"finalDisk":"lead\r\n\r\n$$\r\na\nz\r$$\r\n\nfoot[^x]\r\n\r\n[^x]: verbatim\n","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "mixed");
}

#[test]
fn live_field_updates_share_one_undo() {
    let case = json!({"id":"equation-field-group","source":"|a $abcdef$ b","steps":[{"equation":{"click":0,"latex":"abcdef"}},{"equation":{"set":"aXcdef"},"ownUndo":true},{"equation":{"set":"aXcdeY"}},{"equation":{"set":"aπcdeY"}},{"equation":{"undoDepth":1}},{"equation":{"close":true}}],"final":"a $aπcdeY$ b","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\n");
}

#[test]
fn delimiters_first_promote_only_when_leaving() {
    let case = json!({"id":"equation-pair-leave","source":"A $|$ B","steps":[{"text":"x","textContent":"A $x$ B"},{"key":"ArrowRight","textContent":"A  B","ownUndo":true}],"final":"A $x$ B","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\n");
}

#[test]
fn final_dollar_converts_single_and_double_and_single_line_display() {
    for (id, prefix, spelling, steps, display) in [
        ("single", "a | b", "$x$", vec!["$", "x", "$"], false),
        (
            "double",
            "a | b",
            "$$x$$",
            vec!["$", "$", "x", "$", "$"],
            false,
        ),
        ("display", "|", "$$x$$", vec!["$", "$", "x", "$", "$"], true),
    ] {
        let mut actions = steps
            .into_iter()
            .map(|s| json!({"text":s}))
            .collect::<Vec<_>>();
        actions.push(json!({"equation":{"click":0,"latex":"x","block":display}}));
        actions.push(json!({"equation":{"dismiss":true}}));
        let case = json!({"id":format!("equation-closing-{id}"),"source":prefix,"steps":actions,"final":prefix.replace('|',spelling),"requiresEdit":true});
        crate::quiet_input_tests::run_case(&case, "\n");
    }
}

#[test]
fn currency_inline_code_and_authored_escape_stay_literal() {
    let case = json!({"id":"equation-not-money-or-code","source":"|price $5$ and `match $x$` and \\$z\\$.\n\nEq $\\\\alpha+z$ end.","steps":[{"equation":{"count":1}},{"equation":{"click":0,"latex":"\\alpha+z"}},{"equation":{"set":"\\alpha+X"},"ownUndo":true},{"equation":{"close":true}}],"final":"price $5$ and `match $x$` and \\$z\\$.\n\nEq $\\\\alpha+X$ end.","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\r\n");
}

#[test]
fn isolated_single_line_double_dollar_accepts_multiline_field() {
    let case = json!({"id":"equation-single-line-display","source":"|start\n\n$$x$$\n\nend","steps":[{"equation":{"click":0,"latex":"x","block":true}},{"equation":{"set":"u + v\nw + z"},"ownUndo":true},{"equation":{"close":true}}],"final":"start\n\n$$\nu + v\nw + z\n$$\n\nend","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\r\n");
}

#[test]
fn selection_across_equation_deletes_only_that_range() {
    let case = json!({"id":"equation-cross-selection","source":"AA ‹x $y$ z› BB [auth](./keep 'T') &amp;","steps":[{"key":"Backspace","ownUndo":true}],"final":"AA  BB [auth](./keep 'T') &amp;","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\r\n");
}

#[test]
fn table_equation_uses_own_source_and_rejects_a_stale_callback() {
    let original =
        "| A | B |\n| :--- | ---: |\n| <$not-tag> | $x$<br>[^n] |\n\n[^n]: keep spelling\n";
    let case = json!({"id":"equation-table-and-stale","source":original,"caretByte":2,"steps":[{"equation":{"click":0,"latex":"x"}},{"equation":{"staleAfterReopen":true}},{"equation":{"set":"x+1"},"ownUndo":true},{"equation":{"close":true}}],"final":original.replacen("$x$","$x+1$",1),"requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\r\n");
}

#[test]
fn saving_between_field_changes_keeps_a_separate_undo_point() {
    let case = json!({"id":"equation-save-fences-field","source":"|A $i$ B","steps":[{"equation":{"click":0,"latex":"i"}},{"equation":{"set":"i_1"},"ownUndo":true,"save":true},{"equation":{"set":"i_2"},"ownUndo":true},{"equation":{"undoDepth":2}},{"equation":{"dismiss":true}}],"final":"A $i_2$ B","requiresEdit":true});
    crate::quiet_input_tests::run_case(&case, "\n");
}

#[test]
fn equation_changes_and_footnote_navigation_share_authored_source_ranges() {
    let heading = "[A](<./源 码.md> 'title') ";
    for (id, disk) in [
        ("paragraph", format!("{heading}$x$ [^a] and $$q$$.\r\n\n[^a]: *one* &amp; end\r\n\rneighbor")),
        ("table", "| A | B |\r\n| :--- | ---: |\n| $x$[^a] | $$q$$ |\r\n\r\n[^a]: *one* &amp; end\n\nneighbor".into()),
    ] {
        let source = disk.replace("\r\n", "\n").replace('\r', "\n");
        let mut steps = vec![
            json!({"equation":{"click":0,"latex":"x"}}),
            json!({"equation":{"set":"y"},"ownUndo":true,"save":true}),
            json!({"equation":{"close":true}}),
            json!({"footnote":"a","offset":0,"path":"doc/paragraph","unpublished":true}),
        ];
        // Walk from the actual definition jump into its first formatted word.
        for offset in 1..=7 {
            steps.push(json!({"key":"ArrowRight","offset":offset,"unpublished":true}));
        }
        steps.push(json!({"text":"X","ownUndo":true}));
        let case = json!({
            "id":format!("equation-and-footnote-{id}"), "source":source,
            "caretByte":source.find("$x$").unwrap(), "originalDisk":disk,
            "steps":steps, "finalDisk":disk.replace("$x$","$y$").replace("*one*","*oXne*"),
            "requiresEdit":true
        });
        crate::quiet_input_tests::run_case(&case,"mixed");
    }
}

#[test]
fn editing_an_equation_keeps_a_new_neighboring_footnote_literal_until_reopen() {
    let case = json!({
        "id":"new-footnote-and-equation","source":"A |tail with $x$ and $$q$$.",
        "steps":[{"text":"[^new]","save":true},{"equation":{"click":0,"latex":"x"}},
            {"equation":{"set":"y"},"ownUndo":true},{"equation":{"close":true}}],
        "final":"A [^new]tail with $y$ and $$q$$.","expectTypedNote":"[^new]","requiresEdit":true
    });
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_case(&case, eol);
    }
}
