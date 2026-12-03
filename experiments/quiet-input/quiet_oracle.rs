use fdl_core::{
    editor::core::{Core, Pos, Selection, units},
    markdown::{self, Options},
};
use serde_json::Value;
use std::{fs, path::PathBuf, time::Instant};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let cases: Vec<Value> =
        serde_json::from_slice(&fs::read(args.next().unwrap()).unwrap()).unwrap();
    let out = PathBuf::from(args.next().unwrap());
    fs::create_dir_all(&out).unwrap();
    for c in cases {
        for (eol, separator) in [("LF", "\n"), ("CRLF", "\r\n")] {
            let id = c["id"].as_str().unwrap();
            let source = c["source"]
                .as_str()
                .unwrap()
                .replace(['|', '‹', '›'], "")
                .replace('\n', separator);
            let path = out.join(format!("{id}-{eol}.md"));
            fs::write(&path, source.as_bytes()).unwrap();
            let initial = fs::read_to_string(&path).unwrap();
            let mut core = Core::new(markdown::parse_file(&initial, "fixture", None));
            let anchor = c["quietAnchor"].as_str().unwrap_or("");
            let target = units(&core.doc)
                .into_iter()
                .skip(1)
                .find_map(|unit| {
                    let text = &core.text_of(unit.id)?.text;
                    let offset = if c["quietStart"] == true {
                        0
                    } else if anchor.is_empty() {
                        text.len()
                    } else {
                        text.find(anchor)? + anchor.len()
                    };
                    Some(Pos::new(unit.id, offset))
                })
                .unwrap();
            core.sel = Selection::caret(target);
            if let Some(selected) = c["quietSelection"].as_str() {
                assert!(
                    core.text_of(target.block).unwrap().text[target.offset..].starts_with(selected)
                );
                core.sel.head.offset += selected.len();
            }
            let initial_kind = format!("{:?}", core.block(target.block).unwrap().kind);
            let start = Instant::now();
            for ch in c["type"].as_str().unwrap_or("").chars() {
                core.insert_text(&ch.to_string());
                if ch == ' ' {
                    let _ = core.markdown_block_shortcut()
                        || core.markdown_divider()
                        || core.autolink();
                }
                if ch == '-' {
                    core.markdown_divider();
                }
                core.markdown_inline_shortcut();
            }
            match c["key"].as_str().unwrap() {
                "Enter" => {
                    if !core.markdown_enter_shortcut() {
                        core.enter();
                    }
                }
                "Backspace" => core.backspace(),
                "paste" => core.paste_markdown(c["text"].as_str().unwrap()),
                "commit" => core.insert_text(c["text"].as_str().unwrap()),
                "type" => (),
                unknown => panic!("unknown action {unknown}"),
            }
            let us = start.elapsed().as_micros();
            let save = |core: &Core, old: &str| {
                let (front, _) = markdown::front_matter(old);
                let out = markdown::write_file_with(
                    &core.doc,
                    front,
                    &Options {
                        original: Some(old),
                        ..Default::default()
                    },
                );
                fs::write(&path, out.text).unwrap();
                fs::read_to_string(&path).unwrap()
            };
            let after = save(&core, &initial);
            let kind = format!("{:?}", core.kind_of(core.sel.head.block));
            let undo = core.undo();
            let back = save(&core, &after);
            let mut restored = back.clone();
            let mut steps = usize::from(undo);
            while core.undo() {
                steps += 1;
                restored = save(&core, &restored);
            }
            println!(
                "{}",
                serde_json::json!({"id":id,"eol":eol,"dispatchUs":us,"initialKind":initial_kind,"caretByte":target.offset,"after":after,
                "neighbor":after.contains(c["neighbor"].as_str().unwrap()),"resultKind":kind,
                "undo":undo,"firstUndo":back,"exactUndo":back==initial,"undoSteps":steps,"recovered":restored==initial})
            );
        }
    }
}
