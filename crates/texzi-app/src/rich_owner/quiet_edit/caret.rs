//! The host owns physical line layout and wrap affinity. Words and graphemes
//! within a text block follow the Unicode boundaries.
use super::inline::byte_offset;
use nsh_base::rich_editor::state::{EditorState, KeyEvent, TextSelection, Transaction};
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

/// The first letter of a line gives its direction.
fn rtl_line(text: &str) -> bool {
    text.chars()
        .find(|ch| ch.is_alphabetic())
        .is_some_and(|letter| {
            matches!(
                letter.script(),
                Script::Hebrew
                    | Script::Arabic
                    | Script::Syriac
                    | Script::Thaana
                    | Script::Nko
                    | Script::Samaritan
                    | Script::Mandaic
                    | Script::Adlam
            )
        })
}

/// The boundary that a key goes to: the next grapheme, or the far side of the
/// next word with the blanks in front of it.
fn boundary(text: &str, at: usize, forward: bool, by_word: bool) -> usize {
    let (behind, ahead) = text.split_at(at);
    let blank = |word: &str| word.trim().is_empty();
    match (forward, by_word) {
        (true, false) => ahead
            .graphemes(true)
            .next()
            .map_or(at, |next| at + next.len()),
        (false, false) => behind
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(start, _)| start),
        (true, true) => text
            .split_word_bound_indices()
            .map(|(start, word)| (start + word.len(), word))
            .find(|&(end, word)| end > at && !blank(word))
            .map_or(text.len(), |(end, _)| end),
        (false, true) => text
            .split_word_bound_indices()
            .take_while(|&(start, _)| start < at)
            .filter(|&(_, word)| !blank(word))
            .last()
            .map_or(0, |(start, _)| start),
    }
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
    let target = boundary(&text, byte, forward, by_word);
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
