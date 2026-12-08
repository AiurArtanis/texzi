use super::{Harness, rich_origin::checked};
use crate::{app_shell::Document, editor_owner::NativeView, rich_projection::Projection};
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};
use std::{fs, path::PathBuf, rc::Rc, time::SystemTime};

const INDENT: &str = "texzi.edit.indent";
const OUTDENT: &str = "texzi.edit.outdent";
const LEFT: &str = "Unchanged other group.\n";

struct File(PathBuf);

impl File {
    fn new(contents: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("texzi-indent-{}-{nonce}.md", std::process::id()));
        fs::write(&path, contents).unwrap();
        Self(path)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn caret(doc: &Rc<Document>, needle: &str) {
    let source = doc.source.snapshot().unwrap().rope.to_string();
    let state = doc.gate.session().state();
    let projection = Projection::parse(state.schema(), source.clone()).unwrap();
    let position = projection
        .rich_position(source.find(needle).unwrap() + 1)
        .unwrap() as u32;
    doc.rich_reference
        .api::<RichEditorApi>()
        .unwrap()
        .set_selection(position, position);
}

fn open_command(harness: &mut Harness, id: &str) {
    harness.run("texzi.commandPalette.open");
    harness.focus_query();
    harness.query(id);
}

fn pair(harness: &mut Harness, path: PathBuf) {
    checked(harness, move |shell| {
        let left = shell.add_with_mode(
            NativeView::fixture(LEFT),
            Some("rich-indent-other.md".into()),
            Some(true),
        );
        let right = shell.add_with_mode(
            NativeView::open_file(&path).unwrap(),
            Some(path),
            Some(true),
        );
        shell.activate_primary(left.id);
        let right_view = shell.secondary_document_view(&right).unwrap();
        right_view.gate.to_rich();
        shell.split.set(Some(right_view));
        shell
            .shelf_pair
            .set(Some(crate::app_shell::split_tabs::ShelfPair::new(
                left.id, right.id, false,
            )));
        shell.second_active.set(true);
    });
}

#[test]
fn rich_list_indent_spotlight_commands_save_only_the_active_group_and_undo_once() {
    for (id, caption, original, changed) in [
        (
            INDENT,
            "增加缩进",
            "\u{feff}09) first\r\n10) second甲\n\n<custom>KEEP</custom>\r\n",
            "\u{feff}09) first\r\n    1) second甲\n\n<custom>KEEP</custom>\r\n",
        ),
        (
            OUTDENT,
            "减少缩进",
            "\u{feff}* first\n  * second甲\r\n\n<custom>KEEP</custom>\n",
            "\u{feff}* first\n* second甲\r\n\n<custom>KEEP</custom>\n",
        ),
    ] {
        let file = File::new(original);
        let mut harness = Harness::new();
        assert!(harness.press("escape").consumed());
        pair(&mut harness, file.0.clone());
        checked(&mut harness, |shell| {
            caret(&shell.current().unwrap(), "second")
        });

        open_command(&mut harness, id);
        let _ = harness.option_row(caption, false);
        assert!(harness.press("enter").consumed());
        assert!(harness.state().panel.is_empty());

        let path = file.0.clone();
        let runtime = harness._runtime.handle().clone();
        checked(&mut harness, move |shell| {
            let target = shell.current().unwrap();
            let left = shell.primary().unwrap();
            assert!(shell.second_active.get() && target.displayed_rich());
            assert!(shell.notice.get().is_empty(), "{}", shell.notice.get());
            assert_eq!(left.source.snapshot().unwrap().rope.to_string(), LEFT);
            assert_eq!(left.gate.selection_view().can_history(), (false, false));
            assert_eq!(target.gate.selection_view().can_history(), (true, false));

            runtime
                .block_on(target.source.save_file(path.clone(), true, false))
                .unwrap();
            let edited = fs::read(&path).unwrap();
            assert_eq!(String::from_utf8_lossy(&edited), changed);
            let reopened = NativeView::open_file(&path).unwrap();
            assert_eq!(
                reopened.snapshot().unwrap().rope.to_string(),
                changed.trim_start_matches('\u{feff}').replace("\r\n", "\n")
            );

            shell.run("texzi.edit.undo");
            runtime
                .block_on(target.source.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
            assert_eq!(target.gate.selection_view().can_history(), (false, true));
            eprintln!("rich list {id} active right, saved exact bytes, one Undo restored");
        });
    }
}
