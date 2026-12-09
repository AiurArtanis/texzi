#[path = "../core/src/lib.rs"]
mod mobile_document;
use mobile_document::Document;
use std::{env, fs, path::PathBuf};

#[test]
fn writes_accepted_original_and_copy_using_their_verified_format() {
    let out = PathBuf::from(env::var_os("TEXZI_ANDROID_FIXTURE_DIR").expect("isolated scratch"));
    let a = out.join("accepted-A.md");
    let b = out.join("declined-B.md");
    let c = out.join("copy-C.md");
    let original = "\u{feff}# 试稿\r\n\r\n保留 &amp; B\n尾\r";
    let other = "# 第二份\n";
    let first = original.replacen("试稿", "试稿制", 1);
    let more = first.replacen("试稿制", "试稿制新", 1);
    fs::write(&a, original).unwrap();
    fs::write(&b, other).unwrap();
    let view = |path| Document::open(fs::read(path).unwrap()).unwrap().text().unwrap();
    let old_view = view(&a);
    assert_eq!(view(&b), other);
    assert!(Document::open(vec![0xff]).is_err());
    let entered = old_view.replacen("试稿", "试稿制", 1);
    let bytes = Document::encode_edit(fs::read(&a).unwrap(), &entered).unwrap();
    fs::write(&a, bytes).unwrap();
    assert_eq!(fs::read(&a).unwrap(), first.as_bytes());
    assert_eq!(fs::read(&b).unwrap(), other.as_bytes());
    let draft = entered.replacen("试稿制", "试稿制新", 1);
    fs::write(&c, Document::encode_edit(fs::read(&a).unwrap(), &draft).unwrap()).unwrap();
    assert_eq!(fs::read(&c).unwrap(), more.as_bytes());
    fs::write(&c, Document::encode_edit(fs::read(&c).unwrap(), &old_view).unwrap()).unwrap();
    assert_eq!(fs::read(&c).unwrap(), original.as_bytes());
    assert_eq!(fs::read(&a).unwrap(), first.as_bytes());
}
