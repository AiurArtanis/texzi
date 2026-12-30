use super::*;

const COMMAND: &str = "texzi.text.reverse";
const BRANCH: &str = "texzi.spotlight.branch";

fn open(h: &mut Harness) {
    h.query(COMMAND);
    assert!(
        !h.press("right").consumed(),
        "the search caret keeps this key"
    );
    assert!(h.press("down").consumed());
    assert!(h.press("right").consumed());
    assert!(h.frame_regions.contains_key(BRANCH));
}

#[test]
fn toolbox_command_page_pins_in_place_and_returns_to_the_same_result() {
    let mut h = Harness::new();
    let input = h.input.unwrap();
    open(&mut h);
    let row = *h.active_descendants.get(&input).unwrap();
    for pinned in [true, false] {
        h.press("up");
        h.press("enter");
        assert!(h.frame_regions.contains_key(BRANCH));
        h.with_shell(move |s| {
            assert_eq!(s.settings.toolbox_pins().contains(&COMMAND), pinned);
        });
        h.press("down");
    }
    for back in ["left", "escape"] {
        assert!(h.press(back).consumed());
        assert!(!h.frame_regions.contains_key(BRANCH));
        assert_eq!(h.state().query, COMMAND);
        assert_eq!(h.active_descendants.get(&input), Some(&row));
        assert!(h.press("right").consumed());
    }
}

#[test]
fn toolbox_command_page_records_a_shortcut_and_never_leaves_it_listening() {
    let mut h = Harness::new();
    open(&mut h);
    h.press("down");
    h.press("enter");
    h.with_shell(|s| assert_eq!(s.settings_view.recording(), Some(COMMAND)));
    assert!(h.press("ctrl+alt+j").consumed());
    h.with_shell(|s| {
        assert_eq!(s.settings_view.recording(), None);
        assert_eq!(
            s.settings.shortcut_hint(COMMAND).as_deref(),
            Some("Ctrl+Alt+J")
        );
    });
    assert!(h.frame_regions.contains_key(BRANCH));
    h.press("enter");
    h.with_shell(|s| {
        assert!(s.settings_view.recording().is_some());
        s.close_panel();
    });
    h.with_shell(|s| assert_eq!(s.settings_view.recording(), None));
}

#[test]
fn toolbox_command_page_runs_the_command_that_enter_runs_on_the_result() {
    let mut h = Harness::new();
    open(&mut h);
    assert!(h.press("enter").consumed());
    assert_eq!(h.state().panel, "text-transform");
}
