//! M85-G shares one on-disk Markdown document between the real source and rich panes.
use super::Harness;
use crate::{editor_owner::NativeView, rich_projection::Projection};
use nsh_base::{
    editor::{EditorApi, EditorPosition, EditorSelection, ExternalDocument},
    rich_editor::view::RichEditorApi,
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

// QA M85-G-同档双视图.md / 本地文件.md. Explicit terminators survive checkout normalization.
const ORIGINAL: &str = concat!(
    "\u{feff}---\r\nname: QA-M85\r\n---\n\n# 共同视图\r\n\n",
    "普通正文与 **粗体**、[别名](./本地文件.md)、[[本地文件|Wiki 别名]]。\n\r\n",
    "> [!note]+ 标题\r\n> 引用中持续保留作者字节。\n\n",
    "| 前 | 后 |\r\n| :-- | --: |\n| <em>x</em> | untouched |\r\n\n末尾哨兵无换行",
);
const NEIGHBOR: &str = "# Wiki 本地目标\n\n邻档保持原样。\n";

#[test]
fn shared_source_and_rich_edits_save_reopen_and_restore_one_history() {
    let receipts = std::env::var_os("TEXZI_M85_RECEIPTS").map(PathBuf::from);
    let root = receipts
        .clone()
        .unwrap_or_else(std::env::temp_dir)
        .join(format!(
            "m85-g-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir(&root).unwrap();
    let file = root.join("M85-G-同档双视图.md");
    let neighbor = root.join("本地文件.md");
    fs::write(&file, ORIGINAL).unwrap();
    fs::write(&neighbor, NEIGHBOR).unwrap();

    let mut h = Harness::new();
    let open = file.clone();
    h.with_shell(move |shell| {
        shell.close_panel();
        let left = shell.add_with_mode(
            NativeView::open_file(&open).unwrap(),
            Some(open),
            Some(false),
        );
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        let identity =
            |v: &NativeView| v.inspect(|s, id| (s as *const _, s.view(id).unwrap().doc, id));
        let (store, doc, first) = identity(&left.source);
        let (same_store, same_doc, second) = identity(right.gate.selection_view());
        assert_eq!((store, doc), (same_store, same_doc));
        assert_ne!(first, second);
    });

    let left_bytes = ORIGINAL.replacen("普通正文", "普通源正文", 1);
    let both = left_bytes.replacen("untouched", "un富touched", 1);
    let rt = h._runtime.handle().clone();
    for (step, expected, history, group) in [
        ("open", ORIGINAL, (0, 0), 1),
        ("source", &left_bytes, (1, 0), 1),
        ("rich", &both, (2, 0), 2),
        ("undo-rich", &left_bytes, (1, 1), 1),
        ("undo-source", ORIGINAL, (0, 2), 2),
        ("redo-source", &left_bytes, (1, 1), 1),
        ("redo-rich", &both, (2, 0), 2),
    ] {
        h.with_shell(move |shell| {
            shell.focus_group(group);
            let active = shell.current().unwrap();
            match step {
                "source" => {
                    let api = active.reference.api::<EditorApi>().unwrap();
                    let line = api
                        .value()
                        .lines()
                        .position(|l| l.starts_with("普通正文"))
                        .unwrap();
                    api.set_selections(vec![EditorSelection::caret(EditorPosition::new(
                        line as u32,
                        2,
                    ))]);
                    api.insert("源".into());
                }
                "rich" => {
                    let state = active.gate.session().state();
                    let raw = active.source.snapshot().unwrap().rope.to_string();
                    let byte = raw.find("untouched").unwrap() + 2;
                    let pos = Projection::parse(state.schema(), raw)
                        .unwrap()
                        .rich_position(byte)
                        .unwrap() as u32;
                    let api = active.rich_reference.api::<RichEditorApi>().unwrap();
                    api.set_selection(pos, pos);
                    assert_eq!(api.selection().head, pos);
                    api.insert_text("富".into());
                }
                "undo-rich" | "undo-source" => active.gate.shell_history(true).unwrap(),
                "redo-rich" | "redo-source" => active.gate.shell_history(false).unwrap(),
                "open" => (),
                _ => unreachable!(),
            }
        });
        let (expected, file, rt) = (expected.to_owned(), file.clone(), rt.clone());
        let retain = receipts.is_some();
        h.with_shell(move |shell| {
            let left=shell.primary().unwrap();
            let right=shell.visible_split().unwrap();
            let normalized=expected.trim_start_matches('\u{feff}').replace("\r\n","\n");
            assert_eq!(left.reference.api::<EditorApi>().unwrap().value(),normalized,"{step} source pane");
            let model=right.rich_reference.api::<RichEditorApi>().unwrap().doc_json();
            let schema=right.gate.session().state().schema().clone();
            assert_eq!(model,Projection::parse(&schema,normalized.clone()).unwrap().doc.to_json(),"{step} rich pane");
            assert_eq!(right.gate.status.get(),"","{step} warning");
            let depth=left.source.inspect(|s,v|s.history_depth(s.view(v).unwrap().doc).unwrap());
            assert_eq!(depth,history,"{step} history");
            let writer=shell.current().unwrap();
            assert_eq!(shell.second_active.get(),group==2);
            if step!="open" {rt.block_on(writer.source.save_file(file.clone(),true,false)).unwrap();}
            let bytes=fs::read(&file).unwrap();
            if retain {fs::write(file.with_file_name(format!("{step}.md")),&bytes).unwrap();}
            assert_eq!(bytes,expected.as_bytes(),"{step} saved bytes");
            assert_eq!(fs::read(file.with_file_name("本地文件.md")).unwrap(),NEIGHBOR.as_bytes());
            let reopened=NativeView::open_file(&file).unwrap().snapshot().unwrap().rope.to_string();
            assert_eq!(reopened,normalized,"{step} reopened source");
            assert_eq!(Projection::parse(&schema,reopened).unwrap().doc.to_json(),model,"{step} reopened rich pane");
            eprintln!("M85_SHARED {}",serde_json::json!({"step":step,"group":group,"history":depth,"bytes":bytes.len(),"reopened":true}));
        });
    }
    if receipts.is_none() {
        fs::remove_file(file).unwrap();
        fs::remove_file(neighbor).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
