//! The Android provider owns the URI. This component owns the same text, EOL
//! accounting and reversible edits as the desktop Store.
use std::sync::Arc;
use texzi_document::files::{Encoding, Format, LoadedBytes, encode_body};
use texzi_document::{BoundaryPolicy, DocId, Edit, Store, Transaction};

const BYTE_LIMIT: usize = 1024 * 1024;
const LINE_LIMIT: usize = 32_768;

pub struct Document {
    store: Store,
    id: DocId,
    format: Format,
}

impl Document {
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > BYTE_LIMIT {
            return Err("本移动原型支持最多 1 MiB 的文档".into());
        }
        let loaded = LoadedBytes::decode(Arc::from(bytes), Some(Encoding::Utf8))
            .map_err(|e| format!("需要 UTF-8 文档：{e:?}"))?;
        let format = loaded.format();
        let mut store = Store::new(Default::default());
        let doc = store
            .open_loaded_with_line_limit(loaded, LINE_LIMIT, || false)
            .map_err(|e| format!("无法打开文档：{e:?}"))?;
        Ok(Self {
            store,
            id: doc.doc,
            format,
        })
    }

    pub fn text(&self) -> Result<String, String> {
        let s = self.store.snapshot(self.id).map_err(|e| format!("{e:?}"))?;
        Ok(s.body.source().to_string())
    }

    pub fn encoded(&self) -> Result<Vec<u8>, String> {
        let s = self.store.snapshot(self.id).map_err(|e| format!("{e:?}"))?;
        let bytes = encode_body(&s.body, self.format).map_err(|e| format!("{e:?}"))?;
        if bytes.len() > BYTE_LIMIT {
            return Err("保存后将超过 1 MiB，请先缩短文档".into());
        }
        Ok(bytes)
    }

    /// Preserve the format of the original whose provider bytes were last verified.
    pub fn encode_edit(original: Vec<u8>, text: &str) -> Result<Vec<u8>, String> {
        let mut doc = Self::open(original)?;
        doc.change(text)?;
        doc.encoded()
    }

    /// The view supplies the normalized document. Limit the transaction to the
    /// changed scalars so mixed line endings outside the edit keep their tags.
    pub fn change(&mut self, text: &str) -> Result<(), String> {
        let old = self.text()?;
        if old == text {
            return Ok(());
        }
        if text.len() > BYTE_LIMIT || text.bytes().filter(|&b| b == b'\n').count() >= LINE_LIMIT {
            return Err("本移动原型的文档容量已满".into());
        }
        let start: usize = old
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let end: usize = old[start..]
            .chars()
            .rev()
            .zip(text[start..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let s = self.store.snapshot(self.id).map_err(|e| format!("{e:?}"))?;
        let edit = Edit::input(&s, start..old.len() - end, &text[start..text.len() - end]);
        self.store
            .submit(Transaction {
                doc: self.id,
                base: s.revision,
                edits: vec![edit],
                boundary: BoundaryPolicy::Scalar,
                cancelled: false,
            })
            .map_err(|e| format!("{e:?}"))?;
        Ok(())
    }
}

#[cfg(target_os = "android")]
mod bridge;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_and_failed_encode_cannot_change_another_originals_format() {
        let a = "\u{feff}# 甲\r\n保留 &amp;\n尾\r";
        let b = "# 乙\nB\n";
        let before = Document::open(a.as_bytes().to_vec())
            .unwrap()
            .text()
            .unwrap();
        assert_eq!(
            Document::open(b.as_bytes().to_vec())
                .unwrap()
                .text()
                .unwrap(),
            b
        );
        assert!(Document::encode_edit(vec![0xff], &before).is_err());
        let updated = before.replace('甲', "甲制");
        let bytes = Document::encode_edit(a.as_bytes().to_vec(), &updated).unwrap();
        assert_eq!(bytes, a.replace('甲', "甲制").as_bytes());
        assert_eq!(Document::encode_edit(bytes, &before).unwrap(), a.as_bytes());
        assert_eq!(
            Document::encode_edit(b.as_bytes().to_vec(), b).unwrap(),
            b.as_bytes()
        );
    }

    #[test]
    fn heading_edit_keeps_original_bom_crlf_entity_and_unrelated_mixed_endings() {
        for tail in ["\r\n", "\n", "\r"] {
            let raw = format!("\u{feff}# 试稿\r\n\r\n保留 &amp; B{tail}");
            let mut doc = Document::open(raw.as_bytes().to_vec()).unwrap();
            let before = doc.text().unwrap();
            doc.change(&before).unwrap();
            assert_eq!(doc.encoded().unwrap(), raw.as_bytes());
            doc.change(&before.replacen("试稿", "试稿制", 1)).unwrap();
            let edited = raw.replacen("试稿", "试稿制", 1);
            assert_eq!(doc.encoded().unwrap(), edited.as_bytes());
            assert_eq!(
                Document::open(doc.encoded().unwrap())
                    .unwrap()
                    .text()
                    .unwrap(),
                before.replacen("试稿", "试稿制", 1)
            );
            doc.store.undo(doc.id).unwrap();
            assert_eq!(doc.encoded().unwrap(), raw.as_bytes());
        }
    }

    #[test]
    fn format_overhead_is_checked_before_hand_off_to_provider() {
        let original = "\u{feff}# 试稿\r\n";
        let mut doc = Document::open(original.as_bytes().to_vec()).unwrap();
        let mut text = doc.text().unwrap();
        text.push_str(&"x".repeat(BYTE_LIMIT - text.len()));
        doc.change(&text).unwrap();
        assert!(doc.encoded().is_err());
        doc.store.undo(doc.id).unwrap();
        assert_eq!(doc.encoded().unwrap(), original.as_bytes());
    }

    #[test]
    fn limits_and_invalid_utf8_refuse_without_replacing_content() {
        assert!(Document::open(vec![0xff]).is_err());
        let mut doc = Document::open(b"abc".to_vec()).unwrap();
        assert!(doc.change(&"x".repeat(BYTE_LIMIT + 1)).is_err());
        assert!(doc.change(&"\n".repeat(LINE_LIMIT)).is_err());
        assert_eq!(doc.encoded().unwrap(), b"abc");
    }
}
