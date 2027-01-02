//! Intercept the mounted editor's platform requests inside Core. No system
//! clipboard is attached to this replay.
use super::*;
use nsh_base::rich_editor::view::EditorSession;
use nsh_core::{Command, keymap::Keymap};
use std::sync::Arc;

fn press(core: &mut Core<ApproxTextEngine>, keys: &Keymap, name: &str) {
    let stroke = Keystroke::parse_with(name, false).unwrap();
    let binding = keys.find(stroke, true, false).fired().unwrap();
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(binding as f64))
    ));
}

thread_local! {
    /// Another program holds the clipboard, and it takes no text.
    pub(super) static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn is_write(command: &Command) -> bool {
    matches!(
        command,
        Command::SetClipboard(_) | Command::SetClipboardItem(_)
    )
}

/// What Windows says after each write, and what the editor does with that.
pub(super) fn answer(core: &mut Core<ApproxTextEngine>) {
    let written = vec![("written", PayloadValue::Bool(!HELD.get()))];
    core.component_event(
        ROOT_ID,
        EventKind::ClipboardWrite,
        &EventPayload::Map(written),
    );
    for _ in 0..3 {
        core.run_component_tasks();
        core.commit();
    }
}

fn command<T>(
    core: &mut Core<ApproxTextEngine>,
    mut select: impl FnMut(Command) -> Option<T>,
) -> T {
    let (wrote, found) = (0..8)
        .find_map(|_| {
            core.run_component_tasks();
            core.commit()?
                .items
                .into_iter()
                .find_map(|item| match item {
                    MountItem::Command { command, .. } => {
                        Some((is_write(&command), select(command)?))
                    }
                    _ => None,
                })
        })
        .expect("focused clipboard action must issue a platform request");
    if wrote {
        answer(core);
    }
    found
}

pub(crate) fn read_plain(core: &mut Core<ApproxTextEngine>, keys: &Keymap) -> u32 {
    press(core, keys, "ctrl+shift+v");
    command(core, |cmd| match cmd {
        Command::ReadClipboard {
            id,
            has_only: false,
        } => Some(id),
        _ => None,
    })
}

pub(super) fn markdown(core: &mut Core<ApproxTextEngine>, keys: &Keymap) -> String {
    press(core, keys, "ctrl+shift+m");
    markdown_result(core)
}

pub(super) fn markdown_result(core: &mut Core<ApproxTextEngine>) -> String {
    command(core, |cmd| match cmd {
        Command::SetClipboard(text) => Some(text),
        _ => None,
    })
}

/// The plain text that a key puts there.
pub(super) fn text(core: &mut Core<ApproxTextEngine>, keys: &Keymap, key: &str) -> String {
    press(core, keys, key);
    command(core, |cmd| match cmd {
        Command::SetClipboard(text) => Some(text),
        Command::SetClipboardItem(item) => Some(item.text),
        _ => None,
    })
}

pub(super) fn cut_cells(core: &mut Core<ApproxTextEngine>, keys: &Keymap, expected: &str) {
    press(core, keys, "ctrl+x");
    let item = command(core, |cmd| match cmd {
        Command::SetClipboardItem(item) => Some(item),
        _ => None,
    });
    assert_eq!(item.text, expected);
    let html = item.html.as_deref().expect("native rich clipboard HTML");
    assert!(
        html.contains("data-pm-slice") && html.contains("<tr"),
        "{html}"
    );
}

pub(super) fn copy_cells(core: &mut Core<ApproxTextEngine>, keys: &Keymap) -> (String, String) {
    press(core, keys, "ctrl+c");
    let item = command(core, |cmd| match cmd {
        Command::SetClipboardItem(item) => Some(item),
        _ => None,
    });
    let html = item.html.expect("real rectangular copy provides HTML");
    assert!(html.contains("data-pm-slice") && html.contains("<tr"));
    (item.text, html)
}

pub(super) fn selection(core: &mut Core<ApproxTextEngine>, keys: &Keymap) -> (String, String) {
    press(core, keys, "ctrl+c");
    let item = command(core, |cmd| match cmd {
        Command::SetClipboardItem(item) => Some(item),
        _ => None,
    });
    (item.text, item.html.unwrap_or_default())
}

pub(super) fn copy(
    core: &mut Core<ApproxTextEngine>,
    keys: &Arc<Keymap>,
    session: &EditorSession,
    expected: &str,
) {
    let mut keys = keys.clone();
    for _ in 0..3 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::Keymap(updated) = item {
                    keys = updated;
                }
            }
        }
    }
    press(core, &keys, "ctrl+c");
    let item = command(core, |cmd| match cmd {
        Command::SetClipboardItem(content) => Some(content),
        _ => None,
    });
    assert_eq!(item.text, expected);
    let html = item.html.as_deref().unwrap();
    assert!(
        html.contains("data-pm-slice") && html.contains("<strong>"),
        "{html}"
    );
    let state = session.state();
    assert!(
        state
            .some_prop(|p| p.clipboard_content_parser(&state, &item.text, html, false))
            .is_none()
    );
}
