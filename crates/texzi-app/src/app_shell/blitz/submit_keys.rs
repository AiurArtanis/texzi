//! Per-draft physical edges only. A release from the asynchronous key state
//! alone cannot complete a shortcut whose key-up was lost.
use std::cell::Cell;

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const MAIN: u8 = 4;
const PAD: u8 = 8;
const CTRL: u8 = LEFT | RIGHT;
const ENTER: u8 = MAIN | PAD;

#[derive(Default, Copy, Clone)]
struct State {
    held: u8,
    candidate: bool,
    cancelled: bool,
}

#[derive(Default)]
pub(super) struct Keys(Cell<State>);

impl Keys {
    pub fn reset(&self) {
        self.0.take();
    }

    pub fn edge(&self, event: &nsh_core::KeyEvent, down: bool, busy: bool, waiting: bool) {
        let bit = match event.code.as_ref() {
            "ControlLeft" => LEFT,
            "ControlRight" => RIGHT,
            "Enter" => MAIN,
            "NumpadEnter" => PAD,
            "Modifier" => 0,
            _ => return,
        };
        let m = event.modifiers;
        let mut s = self.0.get();
        if busy || bit == 0 || m.alt || m.shift || m.cmd || m.alt_graph {
            s.candidate = false;
            s.cancelled = true;
        }
        if !down {
            // A key-up clears only its own physical key, in either order.
            s.held &= !bit;
        } else if !event.repeat {
            if waiting {
                s.cancelled = true;
            } else if s.held == 0
                && bit & CTRL != 0
                && !busy
                && !m.alt
                && !m.shift
                && !m.cmd
                && !m.alt_graph
            {
                s.cancelled = false;
            }
            s.candidate = !waiting
                && !s.cancelled
                && bit & ENTER != 0
                && s.held & ENTER == 0
                && s.held & CTRL != 0
                && m.ctrl;
            s.held |= bit;
        }
        self.0.set(s);
    }

    pub fn begin(&self, shortcut: bool) -> bool {
        let mut s = self.0.get();
        let allowed = if shortcut {
            s.candidate && !s.cancelled
        } else {
            s.held == 0
        };
        s.candidate = false;
        s.cancelled = !allowed;
        self.0.set(s);
        allowed
    }

    pub fn released(&self) -> Option<bool> {
        let s = self.0.get();
        (!s.cancelled).then_some(s.held == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: &'static str) -> nsh_core::KeyEvent {
        let mut e = nsh_core::KeyEvent::default();
        e.code = code.into();
        e.modifiers.ctrl = true;
        e
    }

    #[test]
    fn dual_control_requires_both_ups_and_click_needs_no_synthetic_chord() {
        let keys = Keys::default();
        assert!(keys.begin(false));
        assert_eq!(keys.released(), Some(true));
        for name in ["ControlLeft", "ControlRight", "NumpadEnter"] {
            keys.edge(&key(name), true, false, false);
        }
        assert!(keys.begin(true));
        for name in ["NumpadEnter", "ControlLeft"] {
            keys.edge(&key(name), false, false, true);
        }
        assert_eq!(keys.released(), Some(false));
        keys.edge(&key("ControlRight"), false, false, true);
        assert_eq!(keys.released(), Some(true));
    }

    #[test]
    fn each_ctrl_and_each_return_require_their_own_release_in_either_order() {
        for ctrl in ["ControlLeft", "ControlRight"] {
            for enter in ["Enter", "NumpadEnter"] {
                for order in [[enter, ctrl], [ctrl, enter]] {
                    let keys = Keys::default();
                    keys.edge(&key(ctrl), true, false, false);
                    keys.edge(&key(enter), true, false, false);
                    assert!(keys.begin(true));
                    let mut repeat = key(enter);
                    repeat.repeat = true;
                    keys.edge(&repeat, true, false, true);
                    keys.edge(&key(order[0]), false, false, true);
                    assert_eq!(keys.released(), Some(false));
                    keys.edge(&key(order[1]), false, false, true);
                    assert_eq!(keys.released(), Some(true));
                    assert!(!keys.begin(true));
                }
            }
        }
    }

    #[test]
    fn held_through_composition_second_chord_and_unrelated_releases_do_not_submit() {
        let keys = Keys::default();
        assert!(!keys.begin(true));
        assert!(keys.begin(false));
        keys.edge(&key("ControlLeft"), true, false, false);
        keys.edge(&key("Enter"), true, true, false);
        let mut repeat = key("Enter");
        repeat.repeat = true;
        keys.edge(&repeat, true, false, false);
        assert!(!keys.begin(true));
        for other in ["NumpadEnter", "Modifier", "ControlRight"] {
            keys.reset();
            keys.edge(&key("ControlLeft"), true, false, false);
            keys.edge(&key("Enter"), true, false, false);
            assert!(keys.begin(true));
            keys.edge(&key("ControlRight"), false, false, true);
            keys.edge(&key("NumpadEnter"), false, false, true);
            assert_eq!(keys.released(), Some(false));
            keys.edge(&key(other), true, false, true);
            assert_eq!(keys.released(), None);
        }
    }
}
