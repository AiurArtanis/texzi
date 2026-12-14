use super::*;
use std::time::Instant;

struct Files(PathBuf);
impl Files {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "texzi-page-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("source.log")
    }
    fn open(&self, choice: Option<Encoding>, rows: usize) -> io::Result<Book> {
        Book::open(
            self.path(),
            &FileSource::open(&self.path())?,
            choice,
            rows,
            &self.0.join("private"),
            &AtomicBool::new(false),
        )
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mixed_endings_and_three_dirty_pages_survive_independent_saves_and_recovery() {
    for encoding in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
        for bom in [false, true] {
            let files = Files::new();
            let bytes = |text: &str| files::encode(text, Format { encoding, bom }).unwrap();
            let initial = "A😄\r\none\nB\rtwo\r\nC";
            fs::write(files.path(), bytes(initial)).unwrap();
            let mut book = files.open(Some(encoding), 2).unwrap();
            assert_eq!(book.index.len(), 3);
            assert_eq!(book.page(0).unwrap().text, "A😄\r\none");
            assert_eq!(book.page(0).unwrap().endings, "混合");
            assert_eq!(book.page(1).unwrap().text, "B\rtwo");
            assert_eq!(book.page(2).unwrap().text, "C");
            assert!(book.page(3).is_err());
            assert!(files.open(Some(encoding), 2).is_err());
            book.stage(0, "首😄\r\none".into()).unwrap();
            book.checkpoint().unwrap();
            assert_eq!(fs::read(files.path()).unwrap(), bytes(initial));
            assert!(book.page(0).unwrap().staged && !book.page(1).unwrap().staged);
            book.stage(1, "更改\r新增\rtwo".into()).unwrap();
            let saved = book.save(1).unwrap();
            assert_eq!(saved.page(2).unwrap().span.first_line, 6);
            assert_eq!(saved.page(2).unwrap().text, "C");
            assert_eq!(
                fs::read(files.path()).unwrap(),
                bytes("A😄\r\none\n更改\r新增\rtwo\r\nC")
            );
            drop((book, saved));
            // Even a settings change must not remap a staged edit to another page.
            let mut book = files.open(Some(encoding), 1).unwrap();
            assert_eq!(book.dirty_count(), 1);
            assert_eq!(book.page(0).unwrap().text, "首😄\r\none");
            book = book.save(0).unwrap();
            book.stage(2, "末".into()).unwrap();
            book = book.save(2).unwrap();
            assert_eq!(book.dirty_count(), 0);
            assert_eq!(
                fs::read(files.path()).unwrap(),
                bytes("首😄\r\none\n更改\r新增\rtwo\r\n末")
            );
            drop(book);
            assert_eq!(files.open(Some(encoding), 2).unwrap().dirty_count(), 0);
        }
    }
}

#[test]
fn pinned_original_rejects_writers_and_replacement_but_all_edits_export() {
    let files = Files::new();
    fs::write(files.path(), b"a\r\nb\nc").unwrap();
    let mut book = files.open(None, 1).unwrap();
    assert!(File::options().write(true).open(files.path()).is_err());
    book.stage(0, "A".into()).unwrap();
    book.stage(2, "C".into()).unwrap();
    let external = files.0.join("external.txt");
    fs::write(&external, b"replacement").unwrap();
    fs::rename(&external, files.path()).unwrap();
    assert!(book.save(2).is_err());
    assert!(book.save(2).is_err());
    assert_eq!(book.dirty_count(), 2);
    assert!(book.export(&files.path()).is_err());
    assert_eq!(fs::read(files.path()).unwrap(), b"replacement");
    let copy = files.0.join("copy.log");
    book.export(&copy).unwrap();
    assert_eq!(fs::read(copy).unwrap(), b"A\r\nb\nC");
    drop(book);
    assert!(files.open(None, 1).is_err());
    assert_eq!(fs::read(files.path()).unwrap(), b"replacement");
}

#[test]
fn malformed_tail_cancellation_and_nul_never_open_a_writable_page() {
    let files = Files::new();
    for tail in [b"\xf0\x80".as_slice(), b"abc\0x"] {
        let mut raw = b"line\r\n".repeat(12000);
        raw.extend(tail);
        fs::write(files.path(), &raw).unwrap();
        assert!(files.open(Some(Encoding::Utf8), 1000).is_err());
        assert_eq!(fs::read(files.path()).unwrap(), raw);
    }
    fs::write(files.path(), b"ascii").unwrap();
    assert!(
        files
            .open(Some(Encoding::Gb18030WebEncodingRs0844), 1000)
            .is_err()
    );
    let preview = FileSource::open(&files.path()).unwrap();
    assert!(
        Book::open(
            files.path(),
            &preview,
            None,
            1,
            &files.0,
            &AtomicBool::new(true)
        )
        .is_err()
    );
}

#[test]
fn fragments_rejoin_without_splitting_surrogates_or_counting_new_lines() {
    for encoding in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
        let files = Files::new();
        let text = "a".repeat(16383) + &"🙂".repeat(36000) + "\r\nnext\r\n";
        fs::write(
            files.path(),
            files::encode(
                &text,
                Format {
                    encoding,
                    bom: true,
                },
            )
            .unwrap(),
        )
        .unwrap();
        let book = files.open(None, 1).unwrap();
        assert!(book.index.len() > 4);
        assert!(book.index[0].continued);
        let mut actual = String::new();
        for (n, span) in book.index.iter().enumerate() {
            if actual.len() < text.find("\r\n").unwrap() {
                assert_eq!(span.first_line, 1)
            }
            actual.push_str(&book.page(n).unwrap().text);
            actual.push_str(span.edge);
        }
        assert_eq!(actual, text);
        assert_eq!(book.index.last().unwrap().last_line, 3);
    }
}

// Run separately and sample the process from the host. Never allocate a
// whole-file golden. Verify the saved bytes independently in fixed-size rows.
#[test]
#[ignore = "writes and checks a 257 MiB file"]
fn real_257_mib_index_seek_stage_rewrite_and_verify() {
    use std::io::{BufReader, BufWriter, Read};
    const ROWS: usize = 257 * 1024;
    let files = Files::new();
    let mut row = [b'a'; 1024];
    row[1022..].copy_from_slice(b"\r\n");
    let mut writer = BufWriter::with_capacity(1 << 20, File::create_new(files.path()).unwrap());
    for _ in 0..ROWS {
        writer.write_all(&row).unwrap();
    }
    writer.flush().unwrap();
    drop(writer);
    let t = Instant::now();
    let mut book = files.open(None, 1000).unwrap();
    eprintln!(
        "index {:?} pages={} bytes={}",
        t.elapsed(),
        book.index.len(),
        book.size()
    );
    assert_eq!(book.index.len(), ROWS.div_ceil(1000));
    let t = Instant::now();
    let first = book.page(0).unwrap();
    eprintln!("first {:?}", t.elapsed());
    let t = Instant::now();
    let last = book.page(book.index.len() - 1).unwrap();
    eprintln!("last {:?}", t.elapsed());
    assert_eq!(last.span.last_line, ROWS as u64 + 1);
    let t = Instant::now();
    for n in 0..64 {
        assert_eq!(
            book.page(n * 37 % book.index.len())
                .unwrap()
                .text
                .as_bytes()[0],
            b'a'
        );
    }
    eprintln!("64 seeks {:?}", t.elapsed());
    book.stage(0, first.text.replacen('a', "A", 1)).unwrap();
    let mid = book.index.len() / 2;
    book.stage(mid, book.page(mid).unwrap().text.replacen('a', "B", 1))
        .unwrap();
    let t = Instant::now();
    book = book.save(mid).unwrap();
    eprintln!("save {:?}", t.elapsed());
    assert_eq!(book.dirty_count(), 1);
    let target = book.index[mid].first_line as usize;
    drop(book);
    let t = Instant::now();
    let book = files.open(None, 1000).unwrap();
    eprintln!("reopen {:?}", t.elapsed());
    assert_eq!(book.page(0).unwrap().text.as_bytes()[0], b'A');
    let mut input = BufReader::with_capacity(1 << 20, File::open(files.path()).unwrap());
    let mut actual = [0; 1024];
    for n in 1..=ROWS {
        input.read_exact(&mut actual).unwrap();
        row[0] = if n == target { b'B' } else { b'a' };
        assert_eq!(actual, row);
    }
    assert_eq!(input.read(&mut actual).unwrap(), 0);
}

#[test]
fn a_full_journal_can_export_an_extra_page_and_recover_after_saving_a_full_page() {
    let files = Files::new();
    let original = b"a\r\nb\nc\rd";
    fs::write(files.path(), original).unwrap();
    let mut book = files.open(None, 1).unwrap();
    let journal = Journal::base(&files.0.join("private"), &files.path()).with_extension("json");
    let first = "A".repeat(MAX_PAGE);
    let second = "B".repeat(MAX_PAGE);
    book.stage(0, first.clone()).unwrap();
    assert!(book.stage(0, "X".repeat(MAX_PAGE + 1)).is_err());
    book.stage(1, second.clone()).unwrap();
    book.checkpoint().unwrap();
    let before = fs::read(&journal).unwrap();
    assert!(book.stage(2, "Z".into()).is_err());
    let copy = files.0.join("copy.log");
    assert!(
        book.export_with_current(&copy, 2, "X".repeat(MAX_PAGE + 1))
            .is_err()
    );
    assert!(!copy.exists());
    book.export_with_current(&copy, 2, "Z".into()).unwrap();
    assert!(book.export_with_current(&copy, 2, "Q".into()).is_err());
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        format!("{first}\r\n{second}\nZ\rd")
    );
    assert_eq!(fs::read(files.path()).unwrap(), original);
    assert_eq!(fs::read(&journal).unwrap(), before);
    assert_eq!(book.dirty_count(), 2);
    assert_eq!(book.page(2).unwrap().text, "c");
    drop(book);
    let book = files.open(None, 1).unwrap();
    assert_eq!(book.dirty_count(), 2);
    let saved = book.save(0).unwrap();
    drop((book, saved));
    assert_eq!(
        fs::read_to_string(files.path()).unwrap(),
        format!("{first}\r\nb\nc\rd")
    );
    let book = files.open(None, 1).unwrap();
    assert_eq!(book.dirty_count(), 1);
    assert_eq!(book.page(0).unwrap().text, first);
    assert_eq!(book.page(1).unwrap().text, second);
    assert_eq!(book.page(2).unwrap().text, "c");
}

#[test]
#[ignore = "indexes more than two million empty rows with a one-row page preference"]
fn dense_pages_reserve_the_trailing_empty_row_at_the_index_limit() {
    let files = Files::new();
    let bytes = 2 * 1024 * 1024;
    fs::write(files.path(), vec![b'\n'; bytes]).unwrap();
    let book = files.open(None, 1).unwrap();
    assert!(book.index.len() <= MAX_SPANS);
    assert_eq!(book.index.last().unwrap().last_line, bytes as u64 + 1);
    assert!(
        book.index
            .windows(2)
            .all(|w| w[0].end == w[1].start && w[0].last_line + 1 == w[1].first_line)
    );
    assert_eq!(book.index.last().unwrap().end, bytes as u64);
}
