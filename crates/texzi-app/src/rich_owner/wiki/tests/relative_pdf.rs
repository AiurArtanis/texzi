use super::*;

// One blank page, with a valid cross-reference table.
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> >>\nendobj\nxref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n201\n%%EOF\n";

#[test]
fn mounted_named_document_pdf_uses_only_file_request_and_preserves_bytes() {
    let dir = std::env::temp_dir().join(format!(
        "texzi-mounted-pdf-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("QA 源.md");
    let target = dir.join("QA 报告.PDF");
    let raw = "见 [材料](./QA%20报告.PDF)\r\n\r\n[[./QA 报告.PDF|附件名]] 和 ![[QA 报告.PDF|原样]]\n\n[定义链接][r] 和 [未找到](missing.pdf)\n\n[r]: ./QA%20报告.PDF \"原有标题\"\n";
    fs::write(&source, raw).unwrap();
    fs::write(&target, PDF).unwrap();
    FILE.with(|p| *p.borrow_mut() = source.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let mut core = Core::new(DWriteTextEngine::default(), Size::new(px(900.), px(480.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    env.file_requests = true;
    core.set_environment(env);
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<WikiWorkbench>(|| ()));
    let mut m = Mount::default();
    m.settle(&mut core);
    assert!(core.component_event(m.sink.unwrap(), EventKind::Focus, &EventPayload::None));
    m.settle(&mut core);
    let activate = |label: &'static str, m: &mut Mount, core: &mut Core<DWriteTextEngine>| {
        m.inspect(core, move |g| {
            let owner = g.active.borrow().as_ref().unwrap().clone();
            let p = owner.projection.borrow();
            let inside = p.source.find(label).unwrap() + label.chars().next().unwrap().len_utf8();
            let pos = p.rich_position(inside).unwrap();
            drop(p);
            let state = owner.session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), pos, None));
            owner.session.dispatch(tr).unwrap();
        });
        m.settle(core);
        assert!(m.file_opens.is_empty());
        let command = m
            .keys
            .as_ref()
            .unwrap()
            .find(
                Keystroke::parse_with("ctrl+enter", false).unwrap(),
                true,
                false,
            )
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(command as f64))
        ));
        m.settle(core);
    };
    let assert_opened_file = |m: &mut Mount, expected: &std::path::Path| {
        let paths = std::mem::take(&mut m.file_opens);
        let [opened] = paths.as_slice() else {
            panic!("expected one file request, got {paths:?}");
        };
        assert!(opened.is_absolute());
        // Windows can give the fixture's temporary directory in 8.3 form.
        assert_eq!(
            opened.canonicalize().unwrap(),
            expected.canonicalize().unwrap()
        );
    };
    activate("材料", &mut m, &mut core);
    eprintln!("PDF mounted ordinary OpenPath={:?}", m.file_opens);
    assert_opened_file(&mut m, &target);
    activate("定义链接", &mut m, &mut core);
    eprintln!("PDF mounted reference OpenPath={:?}", m.file_opens);
    assert_opened_file(&mut m, &target);
    activate("附件名", &mut m, &mut core);
    let from = source.clone();
    m.inspect(&mut core, move |g| {
        let request = g.take_wiki_activation().expect("active wiki alias");
        assert!(g.accepts_wiki_activation(&request));
        let WikiDestination::ExternalPdf(file) = request.link.destination(Some(&from)).unwrap()
        else {
            panic!("PDF file destination")
        };
        // Mirrors the shell handoff; the Core below records and answers the request with no OS backend.
        let _answer = nsh_core::element::open_path(file);
    });
    m.settle(&mut core);
    eprintln!("PDF mounted wiki OpenPath={:?}", m.file_opens);
    assert_opened_file(&mut m, &target);
    activate("未找到", &mut m, &mut core);
    assert!(m.file_opens.is_empty());
    assert!(m.inspect(&mut core, |g| g.status.get_untracked().contains("无法读取")));
    let second_dir = dir.join("另一个目录");
    fs::create_dir(&second_dir).unwrap();
    let second_doc = second_dir.join("另存.md");
    let second_pdf = second_dir.join("QA 报告.PDF");
    fs::write(&second_doc, raw).unwrap();
    fs::write(&second_pdf, PDF).unwrap();
    let new_path = second_doc.clone();
    m.inspect(&mut core, move |g| {
        g.pdf_document_path.get().unwrap().set(Some(new_path));
    });
    m.settle(&mut core);
    activate("材料", &mut m, &mut core);
    assert_opened_file(&mut m, &second_pdf);
    m.inspect(&mut core, |g| g.pdf_document_path.get().unwrap().set(None));
    m.settle(&mut core);
    activate("材料", &mut m, &mut core);
    assert!(m.file_opens.is_empty());
    assert!(m.inspect(&mut core, |g| g.status.get_untracked().contains("先保存")));
    assert!(m.inspect(&mut core, |g| !g.source.is_dirty().unwrap()));
    assert_eq!(fs::read(&source).unwrap(), raw.as_bytes());
    assert_eq!(fs::read(&target).unwrap(), PDF);
    assert_eq!(fs::read(&second_doc).unwrap(), raw.as_bytes());
    assert_eq!(fs::read(&second_pdf).unwrap(), PDF);
    GATE.with(|g| g.take());
    fs::remove_file(second_doc).unwrap();
    fs::remove_file(second_pdf).unwrap();
    fs::remove_dir(second_dir).unwrap();
    fs::remove_file(source).unwrap();
    fs::remove_file(target).unwrap();
    fs::remove_dir(dir).unwrap();
}
