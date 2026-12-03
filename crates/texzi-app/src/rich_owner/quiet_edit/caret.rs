//! The host owns physical line layout and wrap affinity. Quiet supplies the
//! semantic word/grapheme boundaries for edits within a text block.
use super::inline::byte_offset;
use nsh_base::rich_editor::state::{EditorState, KeyEvent, TextSelection, Transaction};
use quiet_core::editor::core::{next_grapheme, next_word, prev_grapheme, prev_word};

// Quiet 0.2.1 src/editor/bidi.rs::rtl_line (MIT, see vendor/quiet-core/LICENSE).
fn rtl_line(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| {
        matches!(c as u32, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff |
            0x10800..=0x10fff | 0x1e800..=0x1efff)
    })
}

pub(super) fn command(
    state: &EditorState,
    event: &KeyEvent,
    dispatch: &mut dyn FnMut(Transaction),
) -> bool {
    let by_word = event.ctrl || event.mod_key;
    let delete = matches!(event.key.as_str(), "Delete" | "Backspace");
    let move_word = by_word && matches!(event.key.as_str(), "ArrowLeft" | "ArrowRight");
    if !(move_word || delete && !event.shift && state.selection().empty()) {
        return false;
    }
    let sel = state.selection();
    let Ok(at) = state.doc().resolve(sel.head()) else {
        return false;
    };
    let parent = at.parent();
    if !parent.is_textblock()
        || parent.content().size() > 8192
        || (0..parent.child_count()).any(|i| !parent.child(i).is_text())
    {
        return false;
    }
    let text = parent.text_content();
    let Some(byte) = byte_offset(&text, at.parent_offset) else {
        return false;
    };
    let mut forward = matches!(event.key.as_str(), "Delete" | "ArrowRight");
    if move_word {
        let line_start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
        forward ^= rtl_line(text[line_start..].split('\n').next().unwrap_or_default());
    }
    if move_word && !event.shift && !sel.empty() {
        let edge = if forward { sel.to() } else { sel.from() };
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(tr.doc(), edge, None));
        tr.scroll_into_view();
        dispatch(tr);
        return true;
    }
    if (forward && byte == text.len()) || (!forward && byte == 0) {
        return false;
    }
    let target = match (forward, by_word) {
        (false, false) => prev_grapheme(&text, byte),
        (true, false) => next_grapheme(&text, byte),
        (false, true) => prev_word(&text, byte),
        (true, true) => next_word(&text, byte),
    };
    let host = at.start(at.depth) + text[..target].encode_utf16().count();
    let mut tr = state.tr();
    if delete {
        if tr
            .delete(sel.head().min(host), sel.head().max(host))
            .is_err()
        {
            return false;
        }
    } else {
        let anchor = if event.shift { sel.anchor() } else { host };
        tr.set_selection(TextSelection::create(tr.doc(), anchor, Some(host)));
    }
    tr.scroll_into_view();
    dispatch(tr);
    true
}
