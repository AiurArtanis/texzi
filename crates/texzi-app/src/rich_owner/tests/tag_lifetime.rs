//! #285. The invocation, live draft and a retained editor state have distinct lifetimes.
use super::*;
use nsh_core::element::create_root;

fn labels(state: &EditorState) -> Option<Vec<String>> {
    let plugin = state
        .plugins()
        .iter()
        .find(|plugin| plugin.key().name() == "texzi.tags")
        .expect("tag plugin installed");
    let set = plugin.decorations(state)?;
    Some(
        set.find(None, None)
            .iter()
            .map(|d| state.doc().text_between(d.from, d.to, None, None))
            .collect(),
    )
}

#[test]
fn draft_tags_outlive_the_menu_but_not_the_editor_scope() {
    run(|| {
        let (editor, (source, gate)) = create_root(|| {
            let source = NativeView::fixture("#项目\r\n\r\n尾 &amp; #邻\n");
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            (source, gate)
        });
        let (menu, ()) = create_root(|| gate.to_rich());
        menu.dispose();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let session = gate.session();
        let original = session.state();
        assert_eq!(labels(&original).unwrap(), ["#项目", "#邻"]);
        let mut input = original.tr();
        input.insert_text("组", Some(4), Some(4));
        input.set_origin(TransactionOrigin::Input);
        session.dispatch(input).unwrap();
        assert_eq!(bytes(&source), "#项目组\r\n\r\n尾 &amp; #邻\n".as_bytes());
        assert_eq!(labels(&session.state()).unwrap(), ["#项目组", "#邻"]);
        assert!(labels(&original).is_none());
        assert_eq!(md08_depth(&source), (1, 0));

        gate.shell_history(true).unwrap();
        assert_eq!(bytes(&source), "#项目\r\n\r\n尾 &amp; #邻\n".as_bytes());
        assert_eq!(labels(&session.state()).unwrap(), ["#项目", "#邻"]);
        assert_eq!(md08_depth(&source), (0, 1));
        gate.shell_history(false).unwrap();
        assert_eq!(bytes(&source), "#项目组\r\n\r\n尾 &amp; #邻\n".as_bytes());
        let saved = session.state();
        assert_eq!(labels(&saved).unwrap(), ["#项目组", "#邻"]);
        assert_eq!(md08_depth(&source), (1, 0));

        // Keep both the editor state and the weak-registry target reachable.
        // Neither can keep the NSH scope alive or resurrect stale decorations.
        editor.dispose();
        assert!(gate.active.borrow().is_some());
        assert!(labels(&saved).is_none());
        drop(gate);
        assert!(labels(&saved).is_none());
    });
}
