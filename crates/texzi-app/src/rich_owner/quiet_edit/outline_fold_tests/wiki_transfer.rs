//! Two distinct, named documents transfer the mounted Copy command's actual
//! payload in memory. No native clipboard is consulted.
use super::*;

const DESTINATION: &str = "A &amp; here Z\r\n\r\nE &amp; OTHER\n";

fn record(m: &Mounted, name: &str, bytes: &[u8]) {
    if let Some(dir) = &m.receipt {
        fs::write(dir.join(name), bytes).unwrap();
    }
}

fn copy(
    source: &str,
    visible: &str,
    selection: std::ops::Range<usize>,
) -> (PathBuf, String, String) {
    let mut copied = None;
    with_doc(source, |m| {
        let at = m.position("first") + "first ".len();
        m.place(
            at + visible[..selection.start].encode_utf16().count(),
            at + visible[..selection.end].encode_utf16().count(),
        );
        m.key("ctrl+c");
        let (text, html) = m
            .last_clip
            .take()
            .expect("mounted Copy produced both flavors");
        assert_eq!(text, &visible[selection]);
        record(m, "clipboard.txt", text.as_bytes());
        record(m, "clipboard.html", html.as_bytes());
        let original = m.save();
        assert_eq!(original, source.as_bytes());
        record(m, "source.md", &original);
        copied = Some((m.file.clone(), text, html));
    });
    copied.unwrap()
}

fn paste(m: &mut Mounted, text: &str, html: &str) {
    let mut item = nsh_core::PasteEvent::new(text);
    item.html = html.to_owned();
    m.event(
        m.left_sink(),
        EventKind::Paste,
        EventPayload::Paste(Box::new(item)),
    );
}

fn transfer(source: &str, visible: &str, selection: std::ops::Range<usize>, wanted: &str) {
    let (first_path, text, html) = copy(source, visible, selection);
    eprintln!("wiki_transfer text={text:?} html={html:?}");
    with_doc(DESTINATION, |m| {
        assert_ne!(m.file, first_path);
        let at = m.position("here") + 2;
        m.place(at, at);
        record(m, "destination-original.md", DESTINATION.as_bytes());
        paste(m, &text, &html);
        let disk = m.save();
        record(m, "destination-pasted.md", &disk);
        eprintln!("wiki_transfer saved={:?}", String::from_utf8_lossy(&disk));
        m.undo();
        let undone = m.save();
        record(m, "destination-undone.md", &undone);
        assert_eq!(undone, DESTINATION.as_bytes());
        assert_eq!(
            disk,
            DESTINATION
                .replace("here", &format!("he{wanted}re"))
                .as_bytes()
        );
    });
}
#[test]
fn wiki_transfer_aliased() {
    transfer(
        "first [[./page.md|london]] end\n",
        "london",
        0..6,
        "[[./page.md|london]]",
    );
}
#[test]
fn wiki_transfer_bare() {
    transfer("first [[london]] end\n", "london", 0..6, "[[london]]");
}
#[test]
fn wiki_transfer_partial_bare_keeps_target() {
    transfer("first [[london]] end\n", "london", 1..4, "[[london|ond]]");
}
#[test]
fn wiki_transfer_source_can_repeat_the_target_as_an_explicit_alias() {
    transfer(
        "first [[london|london]] end\n",
        "london",
        0..6,
        "[[london|london]]",
    );
}
#[test]
fn wiki_transfer_author_markdown_with_same_scheme() {
    transfer(
        "first [london](quiet-wiki:./page.md) end\n",
        "london",
        0..6,
        "[london](quiet-wiki:./page.md)",
    );
}
#[test]
fn wiki_transfer_mixed_spelling_and_other_marks() {
    let raw = "§ 0: **[[./page.md|london]]** and [london](quiet-wiki:./page.md) / [[bare]]";
    let text = "§ 0: london and london / bare";
    transfer(
        &format!("first {raw} end &amp; untouched\r\n"),
        text,
        0..text.len(),
        raw,
    );
}
#[test]
fn wiki_transfer_cannot_discard_hidden_definitions_between_destination_paragraphs() {
    let (_, text, html) = copy("first [[p|abc]] end\n", "abc", 0..3);
    let destination = "Old left\r\n\r\n[hidden]: ./keep-original\r\n\r\nright End\n";
    with_doc(destination, |m| {
        let from = m.position("left");
        let to = m.position("right") + 5;
        m.place(from, to);
        let old_revision = m.action(|(s, _)| s.snapshot().unwrap().revision);
        paste(m, &text, &html);
        let (revision, status) =
            m.action(|(s, g)| (s.snapshot().unwrap().revision, g[0].status.get_untracked()));
        assert_eq!(revision, old_revision);
        assert!(status.contains("原文未变"), "{status}");
        let bytes = m.save();
        record(m, "destination-refused.md", &bytes);
        assert_eq!(bytes, destination.as_bytes());
    });
}
