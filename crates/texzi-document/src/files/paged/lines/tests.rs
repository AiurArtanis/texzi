use super::super::{Calibration, FileSource, PAGE_BYTES, tests::Fixture};
use super::*;
use crate::files::{Format, encode};
use std::sync::Arc;

fn read(file: &PagedFile, pos: LinePosition, n: usize) -> LinePage {
    file.read_lines(pos, n, &AtomicBool::new(false)).unwrap()
}

#[test]
fn adjacent_pages_partition_mixed_eols_and_cover_every_encoded_byte() {
    for encoding in [
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Gb18030WebEncodingRs0844,
        Encoding::GbkWebEncodingRs0844,
    ] {
        let bom = matches!(
            encoding,
            Encoding::Utf8 | Encoding::Utf16Le | Encoding::Utf16Be
        );
        let original = if encoding == Encoding::GbkWebEncodingRs0844 {
            "首行\r\n\r甲乙\n尾\r\n"
        } else {
            "首😀\r\n\r甲乙\n尾\r\n"
        };
        let format = Format { encoding, bom };
        let bytes = encode(original, format).unwrap();
        let fixture = Fixture::new(&bytes);
        let reader = PagedFile::from_source(
            Arc::new(FileSource::open(&fixture.0).unwrap()),
            Some(encoding),
        )
        .unwrap();
        let normalized = original.replace("\r\n", "\n").replace('\r', "\n");
        let logical: Vec<_> = normalized.split('\n').collect();
        for n in 1..=6 {
            let mut at = reader.first;
            let mut reconstructed = String::new();
            let mut previous: Option<LinePage> = None;
            let pages: Vec<_> = logical.chunks(n).collect();
            for (i, chunk) in pages.iter().enumerate() {
                let current = read(
                    &reader,
                    if i == 0 {
                        LinePosition::First
                    } else {
                        LinePosition::Next(at)
                    },
                    n,
                );
                assert_eq!(current.data.start, at);
                assert_eq!(current.display_text(), chunk.join("\n"));
                assert_eq!(current.rows, chunk.len());
                assert!(!current.limited);
                assert_eq!(current.has_next, i + 1 < pages.len());
                if let Some(prev) = previous {
                    assert_eq!(read(&reader, LinePosition::Previous(at), n), prev);
                }
                at = current.data.end;
                reconstructed.push_str(&current.data.text);
                previous = Some(current);
            }
            assert_eq!(at, reader.len);
            assert_eq!(reconstructed, original);
            let tail = read(&reader, LinePosition::Last, n);
            assert_eq!(
                tail.display_text(),
                logical[logical.len().saturating_sub(n)..].join("\n")
            );
            assert!(!tail.has_next);
        }
        for at in reader.first..reader.len {
            let page = read(&reader, LinePosition::At(at), 1);
            assert!(
                page.data.start <= at && at < page.data.end,
                "{encoding:?} at {at}"
            );
            assert_eq!(page.rows, 1);
        }
    }
}

#[test]
fn ordinary_wide_cjk_and_ten_thousand_rows_reach_the_configured_count() {
    for (count, sample) in [(1_000, "宽字行".repeat(48)), (10_000, "普通行".repeat(12))] {
        let mut source = String::new();
        for i in 1..=count * 2 + 7 {
            source.push_str(&format!("{i:05} {sample}\r\n"));
        }
        let fixture = Fixture::new(source.as_bytes());
        let reader = PagedFile::open(&fixture.0).unwrap();
        let first = read(&reader, LinePosition::First, count);
        assert!(first.data.end > 256 * 1024);
        assert_eq!(first.rows, count);
        assert_eq!(first.display_text().split('\n').count(), count);
        assert!(!first.limited);
        let second = read(&reader, LinePosition::Next(first.data.end), count);
        assert_eq!(second.rows, count);
        assert!(second.data.text.starts_with(&format!("{:05} ", count + 1)));
        let prev = read(&reader, LinePosition::Previous(second.data.start), count);
        assert_eq!(prev, first);
        let rest = read(&reader, LinePosition::Next(second.data.end), count);
        assert_eq!(rest.rows, 8); // seven lines plus the genuine final empty row
        assert_eq!(
            first.data.text + &second.data.text + &rest.data.text,
            source
        );
    }
}

#[test]
fn crlf_at_a_scan_edge_and_an_empty_file_are_never_split() {
    for (encoding, unit_bytes) in [
        (Encoding::Utf8, 1),
        (Encoding::Utf16Le, 2),
        (Encoding::Utf16Be, 2),
    ] {
        let original = "a".repeat(BLOCK as usize / unit_bytes - 1) + "\r\nb\r\n";
        let bytes = encode(
            &original,
            Format {
                encoding,
                bom: true,
            },
        )
        .unwrap();
        let fixture = Fixture::new(&bytes);
        let reader = PagedFile::open(&fixture.0).unwrap();
        let first = read(&reader, LinePosition::First, 1);
        assert!(first.data.text.ends_with("\r\n"));
        assert_eq!(first.data.end - first.data.start, BLOCK + unit_bytes as u64);
        let last = read(&reader, LinePosition::Last, 1);
        assert_eq!(last.data.start, reader.len);
        assert_eq!(last.rows, 1);
        assert_eq!(
            read(&reader, LinePosition::Previous(last.data.start), 1)
                .data
                .text,
            "b\r\n"
        );
    }
    for bytes in [b"".as_slice(), b"\xEF\xBB\xBF", b"\xFF\xFE"] {
        let fixture = Fixture::new(bytes);
        let reader = PagedFile::open(&fixture.0).unwrap();
        let first = read(&reader, LinePosition::First, 1);
        assert_eq!(first, read(&reader, LinePosition::Last, 1));
        assert_eq!(first.rows, 1);
        assert_eq!(first.display_text(), "");
        assert!(!first.has_next);
    }
}

#[test]
fn a_long_line_can_be_traversed_both_ways_without_losing_bytes() {
    let original = "HEAD\n".to_owned() + &"很长😀".repeat(31_271) + "\r\nTAIL";
    let fixture = Fixture::new(original.as_bytes());
    let reader = PagedFile::open(&fixture.0).unwrap();
    let mut all = String::new();
    let mut pos = LinePosition::First;
    let mut fragments = 0;
    loop {
        let p = read(&reader, pos, 1000);
        if p.limited {
            fragments += 1;
        }
        assert_eq!(p.data.start as usize, all.len());
        all.push_str(&p.data.text);
        if !p.has_next {
            break;
        }
        pos = LinePosition::Next(p.data.end);
        let next = read(&reader, pos, 1000);
        assert_eq!(next.data.start, p.data.end);
        assert_eq!(
            read(&reader, LinePosition::Previous(next.data.start), 1000),
            p
        );
    }
    assert!(fragments > 2);
    assert_eq!(all, original);
    let near = read(&reader, LinePosition::At(160_003), 1000);
    assert!(near.limited && near.data.start <= 160_003 && 160_003 < near.data.end);
    assert!(near.data.end - near.data.start <= PAGE_BYTES as u64);
}

#[test]
fn an_ambiguous_long_legacy_seek_can_cancel_and_resume_its_original_logical_request() {
    let text = "x".to_owned() + &"汉".repeat(300_001) + "\r\n末行";
    let encoding = Encoding::Gb18030WebEncodingRs0844;
    let fixture = Fixture::new(
        &encode(
            &text,
            Format {
                encoding,
                bom: false,
            },
        )
        .unwrap(),
    );
    let reader = PagedFile::open(&fixture.0).unwrap();
    let at = 400_001;
    let pos = LinePosition::At(at);
    let cancel = AtomicBool::new(true);
    assert!(
        matches!(reader.read_lines(pos, 1000, &cancel), Err(LineReadError::File(e)) if e.kind() == io::ErrorKind::Interrupted)
    );
    let Err(LineReadError::Calibrate(target)) =
        reader.read_lines(pos, 1000, &AtomicBool::new(false))
    else {
        panic!("the arbitrary GB18030 phase is ambiguous");
    };
    let mut checkpoint = reader.scan_start(target);
    while let Calibration::More(next) = reader.calibrate_step(target, checkpoint).unwrap() {
        checkpoint = next;
    }
    let page = read(&reader, pos, 1000);
    assert!(page.limited && page.data.start <= at && at < page.data.end);
    assert_eq!(page.data.start % 2, 1);
    assert!(page.data.text.chars().all(|c| c == '汉'));
}
