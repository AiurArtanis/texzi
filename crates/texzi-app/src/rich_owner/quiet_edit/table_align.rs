use crate::rich_projection::table_alignment;
use nsh_base::rich_editor::state::{EditorState, KeyEvent, Transaction};

pub(super) fn key(event: &KeyEvent) -> Option<&'static str> {
    if !(event.ctrl || event.mod_key) || !event.shift || event.alt || event.meta {
        return None;
    }
    match event.key.to_ascii_lowercase().as_str() {
        "l" => Some("left"),
        "e" => Some("center"),
        "r" => Some("right"),
        _ => None,
    }
}
pub(super) fn command(
    state: &EditorState,
    value: &str,
    dispatch: &mut dyn FnMut(Transaction),
) -> Result<(), String> {
    if table_alignment::columns(state).is_some() {
        let tr = table_alignment::transaction(state, Some(value))?;
        if tr.doc_changed() {
            dispatch(tr);
        }
    }
    Ok(())
}
