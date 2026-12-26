use super::*;
use crate::app_shell::{QuickScope, templates};

fn choose(m: &mut Mounted, shell: &Rc<Shell>, key: &str) {
    let s = shell.clone();
    let key = key.to_owned();
    observe(m, move || {
        s.open_spotlight(QuickScope::Commands);
        assert!(
            templates::items(&s)
                .iter()
                .any(|row| row.id.strip_prefix("template:") == Some(key.as_str()))
        );
        templates::run(&s, &key);
        assert_eq!(s.panel.get(), templates::PANEL, "{}", s.notice.get());
    });
    m.pump();
}

fn field(m: &Mounted, label: &str) -> NodeId {
    let matching: Vec<_> = m
        .inputs
        .iter()
        .copied()
        .filter(|id| m.labels.get(id).is_some_and(|s| s == label))
        .collect();
    assert_eq!(matching.len(), 1, "{label}: {:?}", m.labels);
    matching[0]
}
fn press(m: &mut Mounted, label: &str) {
    let matching: Vec<_> = m
        .labels
        .iter()
        .filter_map(|(id, s)| (s == label && m.core.listens(*id, EventKind::Press)).then_some(*id))
        .collect();
    assert_eq!(matching.len(), 1, "{label}: {:?}", m.labels);
    m.event(matching[0], EventKind::Press, EventPayload::None);
}
fn fill(m: &mut Mounted, label: &str, value: &str) {
    let field = field(m, label);
    m.event(
        field,
        EventKind::ChangeText,
        EventPayload::Text {
            text: value.into(),
            count: 1,
        },
    );
}

#[test]
fn template_registration_separates_personal_and_workspace_and_rejects_changed_selection() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "L个人{{1:内容}}资料库{{1:填写}}R";
    let file = FixtureFile::new(original);
    let (mut m, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut m);
    let dir = file.0.parent().unwrap().to_owned();
    let s = shell.clone();
    observe(&mut m, move || s.root.set(Some(dir)));
    let end = original.find("资料库").unwrap();
    for (key, range) in [("personal", 1..end), ("library", end..original.len() - 1)] {
        let d = doc.clone();
        observe(&mut m, move || {
            d.source
                .find_select(d.source.snapshot().unwrap().revision, &[range])
                .unwrap()
        });
        choose(&mut m, &shell, key);
        fill(&mut m, "1. 模板名称", "重名");
        press(&mut m, "保存模板");
        assert_eq!(history(&doc), (0, 0));
    }
    let s = shell.clone();
    let (library, personal) = observe(&mut m, move || {
        let matching = templates::items(&s)
            .into_iter()
            .filter(|r| r.label.contains("重名"))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 2);
        assert!(matching[0].label.contains("资料库"));
        assert!(matching[1].label.contains("个人"));
        let key = |i: usize| {
            matching[i]
                .id
                .strip_prefix("template:")
                .unwrap()
                .to_string()
        };
        (key(0), key(1))
    });
    choose(&mut m, &shell, &library);
    fill(&mut m, "1. 填写", "甲");
    press(&mut m, "取消");
    choose(&mut m, &shell, &personal);
    fill(&mut m, "1. 内容", "乙");
    let d = doc.clone();
    observe(&mut m, move || {
        d.source
            .find_select(d.source.snapshot().unwrap().revision, &[0..0])
            .unwrap()
    });
    press(&mut m, "插入模板");
    assert_eq!(body_bytes(&mut m, &doc), original.as_bytes());
    assert_eq!(history(&doc), (0, 0));
    press(&mut m, "取消");
    let s = shell.clone();
    observe(&mut m, move || {
        s.root.set(None);
        let items = templates::items(&s);
        assert!(!items.iter().any(|r| r.id.ends_with(&library)));
        assert!(items.iter().any(|r| r.id.ends_with(&personal)));
    });
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

#[test]
fn template_single_undo_preserves_neighbors_and_ime_does_not_submit() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for rich in [false, true] {
        let original = if rich {
            "左🙂\n\n插入\n\n右"
        } else {
            "左🙂插入右"
        };
        let file = FixtureFile::new(original);
        let (mut m, shell, doc) = mount(&file.0, &runtime);
        focus_input(&mut m);
        let a = original.find("插入").unwrap();
        let b = original.find('右').unwrap() - if rich { 2 } else { 0 };
        let d = doc.clone();
        observe(&mut m, move || {
            d.source
                .find_select(d.source.snapshot().unwrap().revision, &[a..b])
                .unwrap()
        });
        if rich {
            switch_rich(&mut m, &doc)
        }
        choose(&mut m, &shell, "meeting");
        fill(&mut m, "1. 议题", "周会");
        press(&mut m, "取消");
        assert_eq!(body_bytes(&mut m, &doc), original.as_bytes());
        choose(&mut m, &shell, "week");
        fill(&mut m, "1. 本周完成", "甲");
        fill(&mut m, "2. 下周计划", "乙");
        press(&mut m, "取消");
        choose(&mut m, &shell, "reading");
        fill(&mut m, "1. 书名", "红楼梦");
        fill(&mut m, "2. 摘录", "满纸荒唐言");
        let field = field(&m, "3. 感想");
        for composing in [true, false] {
            m.event(
                field,
                EventKind::CompositionChange,
                EventPayload::Map(vec![("composing", PayloadValue::Bool(composing))]),
            );
            let s = shell.clone();
            observe(&mut m, move || assert_eq!(s.panel_composing(), composing));
        }
        fill(&mut m, "3. 感想", "重读");
        assert_eq!(history(&doc), (0, 0));
        press(&mut m, "插入模板");
        let after = String::from_utf8(body_bytes(&mut m, &doc)).unwrap();
        assert!(
            after.starts_with(&format!("{}## 读书摘录 · ", &original[..a])),
            "{after}"
        );
        // Existing LF remains LF. A one-line Windows document defaults to CRLF.
        let eol = if rich { "\n" } else { "\r\n" };
        assert!(
            after.ends_with(&format!(
                "日{eol}{eol}《红楼梦》{eol}{eol}> 满纸荒唐言{eol}{eol}感想：重读{}",
                &original[b..]
            )),
            "{after}"
        );
        assert_eq!(history(&doc), (1, 0));
        focus_input(&mut m);
        m.key_in("ctrl+z", true);
        assert_eq!(body_bytes(&mut m, &doc), original.as_bytes());
        assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
    }
}
#[test]
fn template_preview_cannot_apply_after_revision_changes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new("AB");
    let (mut m, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut m);
    choose(&mut m, &shell, "week");
    fill(&mut m, "1. 本周完成", "完成");
    fill(&mut m, "2. 下周计划", "继续");
    let d = doc.clone();
    observe(&mut m, move || {
        let s = d.source.snapshot().unwrap();
        d.source
            .edit_scoped(
                s.revision,
                s.view_epoch,
                vec![(2..2, "C".into())],
                s.selections,
                texzi_document::InputKind::Structural,
            )
            .unwrap();
        d.source.notify();
    });
    m.pump();
    press(&mut m, "插入模板");
    assert_eq!(body_bytes(&mut m, &doc), b"ABC");
    assert_eq!(history(&doc), (1, 0));
    assert_eq!(fs::read(&file.0).unwrap(), b"AB");
}
