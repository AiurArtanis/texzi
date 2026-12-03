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
