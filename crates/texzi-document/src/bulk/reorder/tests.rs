use crate::{
    Affinity, HistoryBudget, ModeTag, SelectionSet, SourceByte, Store,
    files::{Encoding, Format, LoadedBytes, encode_body, save},
};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    sync::Arc,
};

#[test]
fn swap_saves_original_gb_wire_alias_and_undo_restores_bytes() {
    for (encoding, alias) in [
        (Encoding::GbkWebEncodingRs0844, &[0xa2, 0xe3][..]),
        (Encoding::Gb18030WebEncodingRs0844, &[0x80][..]),
    ] {
        let format = Format {
            encoding,
            bom: false,
        };
        let original: Arc<[u8]> = [b"First\r\n\r\nB".as_slice(), alias, b"\n"].concat().into();
        let expected = [b"B".as_slice(), alias, b"\r\n\r\nFirst\n"].concat();
        let file = std::env::temp_dir().join(format!(
            "texzi-move-wire-{:016x}.md",
            RandomState::new().hash_one(std::process::id())
        ));
        fs::write(&file, &original).unwrap();
        let mut store = Store::new(HistoryBudget::default());
        let (s, _) = LoadedBytes::decode(original.clone(), Some(encoding))
            .unwrap()
            .attach(&mut store)
            .unwrap();
        let sel = SelectionSet::caret(&s, 2);
        let v = store
            .open_view(s.doc, ModeTag::Rich, sel.clone(), sel.selections[0].head, 0)
            .unwrap();
        let result = store
            .swap_source_blocks(v.id, s.revision, v.epoch, 0..5, 7..11)
            .unwrap();
        let mapped = result
            .map_anchor(SourceByte::at(&s, 8), Affinity::After)
            .unwrap();
        assert_eq!(mapped.offset, 1);
        let after = encode_body(&result.snapshot.body, format).unwrap();
        save::write(&file, &after, Some(&original)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), expected);
        let undo = store
            .undo_view(v.id, store.view(v.id).unwrap().epoch)
            .unwrap();
        let restored = encode_body(&undo.snapshot.body, format).unwrap();
        save::write(&file, &restored, Some(&after)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original.as_ref());
        assert_eq!(
            store.view(v.id).unwrap().selection.selections[0]
                .head
                .position
                .offset,
            2
        );
        fs::remove_file(file).unwrap();
    }
}

#[test]
fn indented_move_maps_source_byte_alias_and_another_views_caret_across_undo() {
    let format = Format {
        encoding: Encoding::Gb18030WebEncodingRs0844,
        bom: false,
    };
    let original: Arc<[u8]> = b"- A\r\n- B\x80\r\n- C\n".as_slice().into();
    let file = std::env::temp_dir().join(format!(
        "texzi-indented-wire-{:016x}.md",
        RandomState::new().hash_one(std::process::id())
    ));
    fs::write(&file, &original).unwrap();
    let mut store = Store::new(HistoryBudget::default());
    let (s, _) = LoadedBytes::decode(original.clone(), Some(format.encoding))
        .unwrap()
        .attach(&mut store)
        .unwrap();
    let raw = s.body.source().to_string();
    let begin = raw.find("- B").unwrap();
    let last = raw.find("- C").unwrap();
    let eof = raw.len();
    let sel = SelectionSet::caret(&s, begin + 2);
    let v = store
        .open_view(s.doc, ModeTag::Rich, sel.clone(), sel.selections[0].head, 0)
        .unwrap();
    let other = SelectionSet::caret(&s, last + 2);
    let pane = store
        .open_view(
            s.doc,
            ModeTag::Rich,
            other.clone(),
            other.selections[0].head,
            0,
        )
        .unwrap();
    let plan = super::SourceSwap::reindent(begin..last, last..eof, &[begin], 2).unwrap();
    let result = store
        .move_source_block(v.id, s.revision, v.epoch, plan)
        .unwrap();
    assert_eq!(
        store.view(pane.id).unwrap().selection.selections[0]
            .head
            .position
            .offset,
        begin + 2
    );
    let expected = b"- A\r\n- C\n  - B\x80\r\n";
    let saved = encode_body(&result.snapshot.body, format).unwrap();
    save::write(&file, &saved, Some(&original)).unwrap();
    assert_eq!(fs::read(&file).unwrap(), expected);
    let undo = store
        .undo_view(v.id, store.view(v.id).unwrap().epoch)
        .unwrap();
    assert_eq!(
        store.view(pane.id).unwrap().selection.selections[0]
            .head
            .position
            .offset,
        last + 2
    );
    let restored = encode_body(&undo.snapshot.body, format).unwrap();
    save::write(&file, &restored, Some(&saved)).unwrap();
    assert_eq!(fs::read(&file).unwrap(), original.as_ref());
    fs::remove_file(file).unwrap();
}
