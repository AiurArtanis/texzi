use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "texzi-wiki-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn source_spelling_aliases_and_utf8_spans_survive_both_line_endings() {
    for eol in ["\n", "\r\n"] {
        let doc = [
            "# 源",
            "",
            "邻字 [[./文档 空间/同 名目标#上层#目标 标题|作者 别名]] 与 [[#源]]。",
            "",
            "| 位置 |",
            "| --- |",
            r"| [[笔记\|格内]] |",
        ]
        .join(eol);
        let index = WikiIndex::new(&doc);
        let links = index.links();
        assert_eq!(links.len(), 3);
        for link in links {
            assert_eq!(&doc[link.source.clone()], link.authored());
            assert_eq!(index.link_at(link.source.start), Some(link));
            assert_eq!(index.link_at(link.source.end - 1), Some(link));
            assert_ne!(index.link_at(link.source.end), Some(link));
        }
        assert_eq!(links[0].label(), "作者 别名");
        assert_eq!(links[0].parts(), ("./文档 空间/同 名目标", "目标 标题"));
        assert_eq!(links[1].destination(None), Ok(WikiDestination::Current));
        assert_eq!(links[2].label(), "格内");
        assert_eq!(links[2].parts(), ("笔记", ""));
    }
}

#[test]
fn only_live_text_is_indexed() {
    let doc = "---\nprivate: [[YAML]]\n---\n\n".to_owned()
        + r"\[[escaped]] ![[embedded]] \x60[[inline]]\x60 [ordinary [[label]]](https://example.invalid) $[[math]]$"
            .replace(r"\x60", "\x60").as_str()
        + "\n\n~~~txt\n# Fake\n[[fenced]]\n~~~\n\n[ref]: ./[[definition]].md\n\n"
        + "[[not\none line]] [[]] [[a|]] [[|b]] [[valid]]";
    let index = WikiIndex::new(&doc);
    assert_eq!(
        index
            .links()
            .iter()
            .map(|x| x.authored())
            .collect::<Vec<_>>(),
        ["[[valid]]"]
    );
    assert_eq!(index.heading("Fake"), None);
}

#[test]
fn headings_match_quiet_and_read_the_live_revision() {
    let doc =
        "# **第一** 标题\n\n~~~md\n# Real Header\n~~~\n\nReal Header\n---\n\n### REAL HEADER\n";
    let index = WikiIndex::new(doc);
    assert_eq!(index.heading("第一-标题"), doc.find("第一"));
    assert_eq!(index.heading("real-header"), doc.find("Real Header\n---"));
    let new = doc.replace("Real Header\n---", "尚未保存\n---");
    assert_eq!(
        WikiIndex::new(&new).heading("尚未保存"),
        new.find("尚未保存")
    );
    assert_eq!(index.heading("nonexistent"), None);
}

#[test]
fn relative_pages_follow_author_spelling_without_searching_other_roots() {
    let root = TempDir::new();
    let source = root.path().join("source.md");
    fs::write(&source, "# 源").unwrap();
    let wiki = WikiIndex::new(
        "[[./文档 空间/同 名目标#目标 标题|别名]] [[./别处/同 名目标]] [[缺少]] [[./source.md]] [[同级.markdown]]",
    );
    let mut files = vec![];
    for dir in ["文档 空间", "别处"] {
        let sub = root.path().join(dir);
        fs::create_dir(&sub).unwrap();
        let file = sub.join("同 名目标.md");
        fs::write(&file, dir).unwrap();
        files.push(fs::canonicalize(file).unwrap());
    }
    let links = wiki.links();
    for (link, file) in links.iter().zip(files.iter()) {
        assert_eq!(
            link.destination(Some(&source)),
            Ok(WikiDestination::File(file.clone()))
        );
        assert_eq!(link.destination(None), Err(WikiError::UnsavedDocument));
    }
    assert_ne!(files[0], files[1]);
    assert_eq!(
        links[2].destination(Some(&source)),
        Err(WikiError::FileUnavailable)
    );
    assert_eq!(
        links[3].destination(Some(&source)),
        Ok(WikiDestination::Current)
    );
    let peer = root.path().join("同级.markdown");
    fs::write(&peer, "# markdown").unwrap();
    assert_eq!(
        links[4].destination(Some(&source)),
        Ok(WikiDestination::File(fs::canonicalize(peer).unwrap()))
    );
    let missing_peer = WikiIndex::new("[[同 名目标]]");
    assert_eq!(
        missing_peer.links()[0].destination(Some(&source)),
        Err(WikiError::FileUnavailable)
    );
    for name in [
        "..",
        "../other",
        "/etc/test",
        r"D:\temp\file",
        r"\\server\share",
        "https://example.invalid",
        "AUX.txt",
        "dir/NUL.md",
        "dir//file",
        "a:b.md",
    ] {
        let index = WikiIndex::new(&format!("[[{name}]]"));
        if let Some(link) = index.links().first() {
            assert_eq!(
                link.destination(Some(&source)),
                Err(WikiError::UnsupportedTarget),
                "{name}"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn local_junction_cannot_escape_the_document_directory() {
    use std::os::windows::fs::MetadataExt;
    let root = TempDir::new();
    let local = root.path().join("local");
    let outside = root.path().join("other");
    fs::create_dir(&local).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("Only.md"), "outside").unwrap();
    fs::write(outside.join("Only.pdf"), b"%PDF-1.4\n%%EOF\n").unwrap();
    let junction = local.join("alias");
    // mklink is the native Windows directory-junction creator; both directory
    // arguments are fixed relative names inside this synthetic temp project.
    let status = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J", "alias", r"..\other"])
        .current_dir(&local)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    assert_ne!(
        fs::symlink_metadata(&junction).unwrap().file_attributes() & 0x400,
        0
    );
    let index = WikiIndex::new("[[alias/Only]]");
    assert_eq!(
        resolve_relative_pdf(Some(&local.join("source.md")), "alias/Only.pdf"),
        Err(WikiError::UnsupportedTarget)
    );
    assert_eq!(
        index.links()[0].destination(Some(&local.join("source.md"))),
        Err(WikiError::UnsupportedTarget)
    );
    fs::remove_dir(&junction).unwrap();
    assert_eq!(fs::read(outside.join("Only.md")).unwrap(), b"outside");
}

#[test]
fn local_pdf_resolution_is_explicit_relative_and_extension_limited() {
    let root = TempDir::new();
    let source = root.path().join("原 源.md");
    let child = root.path().join("附件");
    fs::create_dir(&child).unwrap();
    let pdf = child.join("报告 A.PdF");
    fs::write(&pdf, b"%PDF-1.7\n%%EOF\n").unwrap();
    fs::write(&source, "原文\r\n").unwrap();
    assert_eq!(
        markdown_pdf_path("./附件/报告%20A.PdF").as_deref(),
        Some("./附件/报告 A.PdF")
    );
    let wiki = WikiIndex::new("[[./附件/报告 A.PdF|讲义]] ![[./附件/报告 A.PdF|原样]]");
    assert_eq!(wiki.links().len(), 1);
    let WikiDestination::ExternalPdf(resolved) =
        wiki.links()[0].destination(Some(&source)).unwrap()
    else {
        panic!("expected the local PDF destination");
    };
    assert!(resolved.is_absolute());
    assert_eq!(
        resolved.canonicalize().unwrap(),
        pdf.canonicalize().unwrap()
    );
    assert_eq!(
        wiki.links()[0].destination(None),
        Err(WikiError::UnsavedDocument)
    );
    assert_eq!(
        resolve_relative_pdf(Some(&source), "absent.pdf"),
        Err(WikiError::FileUnavailable)
    );
    let dir = root.path().join("目录.pdf");
    fs::create_dir(&dir).unwrap();
    fs::write(root.path().join("not-a-pdf.pdf"), b"ordinary text").unwrap();
    for name in [
        "not-a-pdf.pdf",
        "目录.pdf",
        "./file.png",
        "../file.pdf",
        "/file.pdf",
        "//remote/file.pdf",
        r"C:\local.pdf",
        "ftp://example.invalid/file.pdf",
        "NUL.pdf",
        "a.pdf:stream",
        "a.pdf#page=2",
    ] {
        assert_eq!(
            resolve_relative_pdf(Some(&source), name),
            Err(WikiError::UnsupportedTarget),
            "{name}"
        );
    }
    for encoded in [
        "%2e%2e/file.pdf",
        "docs%2fdir/file.pdf",
        "%5c/file.pdf",
        "%00/file.pdf",
        "%ff.pdf",
        "bad%2.pdf",
        "NUL%3afile.pdf",
    ] {
        assert!(markdown_pdf_path(encoded).is_none(), "{encoded}");
    }
}
