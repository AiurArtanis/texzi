use super::super::sidebar;
use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Size,
    element::{Environment, Root},
    platform::Os,
};
use std::{collections::HashMap, time::Instant};

const SOURCE: &str = "---\ntitle: ONLY_CARD_06\ntags: [ONLY_CHIP_06]\n# ONLY_COMMENT_06\n---\n\n[cat](https://local/cat) ONLY_BODY_06\n";

#[derive(Clone, Default, Debug)]
struct Observed {
    result: Option<(String, u64)>,
    rows: Vec<(usize, usize)>,
    notice: String,
    rich: bool,
    bytes: Vec<u8>,
}
thread_local! {
    static CURRENT: RefCell<Observed> = RefCell::default();
}

#[component]
fn CardSearchWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(SOURCE),
        Some("fields.md".into()),
        Some(true),
    );
    shell.drawer().set(true);
    shell.panel.set("folder".into());
    let read = shell.clone();
    effect(move || {
        let st = &read.find_panel;
        let result = if st.index_ready.get() {
            st.index
                .borrow()
                .as_ref()
                .map(|index| (st.query.get(), index.results.total))
        } else {
            None
        };
        let rows = sidebar::sidebar_rows(&read).map_or_else(Vec::new, |(hits, _)| {
            hits.into_iter().map(|h| (h.line, h.column)).collect()
        });
        CURRENT.with_borrow_mut(|out| {
            *out = Observed {
                result,
                rows,
                notice: st.status.get(),
                rich: doc.displayed_rich(),
                bytes: doc.source.search_snapshot().unwrap().0.body.to_utf8(),
            }
        });
    });
    render_shell(shell)
}

struct Workbench {
    core: Core<ApproxTextEngine>,
    input: Option<NodeId>,
    labels: HashMap<NodeId, String>,
}

impl Workbench {
    fn new() -> Self {
        let size = Size::new(px(1320.0), px(820.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        CURRENT.with_borrow_mut(|state| *state = Observed::default());
        core.mount_root(&Root::new::<CardSearchWorkbench>(|| ()));
        let mut app = Self {
            core,
            input: None,
            labels: HashMap::new(),
        };
        app.settle();
        app
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Input { id, config } if config.placeholder == "搜索当前文件" =>
                        {
                            self.input = Some(id);
                        }
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label.as_deref() {
                                self.labels.insert(id, label.to_owned());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
            // In the native workbench Engine forwards these completed layout
            // events. The card uses its measured width to show its summary.
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    nsh_core::element::JsEvent::Event(id, kind, data) => {
                        self.core.component_event(id, kind, &data);
                    }
                    nsh_core::element::JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        self.core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    fn query(&mut self, q: &str, total: u64) -> Observed {
        assert!(self.core.component_event(
            self.input.expect("mounted sidebar input"),
            EventKind::ChangeText,
            &EventPayload::Text {
                text: q.into(),
                count: 1
            }
        ));
        self.expect_count(q, total)
    }

    fn expect_count(&mut self, q: &str, total: u64) -> Observed {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.settle();
            let state = CURRENT.with_borrow(Clone::clone);
            if state
                .result
                .as_ref()
                .is_some_and(|(query, n)| query == q && *n == total)
            {
                assert!(state.rich);
                assert_eq!(state.bytes, SOURCE.as_bytes());
                return state;
            }
            assert!(
                Instant::now() < deadline,
                "expected {q}/{total}, observed {state:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn press(&mut self, prefix: &str) {
        let id = self
            .labels
            .iter()
            .find_map(|(&id, text)| text.starts_with(prefix).then_some(id))
            .unwrap_or_else(|| {
                panic!(
                    "missing {prefix}, mounted labels: {:?}",
                    self.labels.values()
                )
            });
        assert!(
            self.core
                .component_event(id, EventKind::Press, &EventPayload::None)
        );
        self.settle();
    }
}

#[test]
fn sidebar_search_reacts_to_mounted_card_fields_summary_and_raw_source() {
    let mut app = Workbench::new();
    assert_eq!(app.query("ONLY_CARD_06", 1).rows, [(2, 8)]);
    app.press("fields.md 第 2 行第 8 列");
    assert!(!CURRENT.with_borrow(|s| s.notice.contains("变化")));
    assert_eq!(app.query("ONLY_CHIP_06", 1).rows, [(3, 8)]);
    app.query("ONLY_COMMENT_06", 0);
    app.query("ONLY_CARD_06", 1);
    app.press("折叠笔记属性");
    app.expect_count("ONLY_CARD_06", 0);
    app.query("ONLY_CHIP_06", 1);
    app.press("展开笔记属性");
    app.press("显示只读 YAML 原文");
    assert_eq!(app.query("ONLY_COMMENT_06", 1).rows, [(4, 3)]);
    app.press("fields.md 第 4 行第 3 列");
    assert_eq!(app.query("ONLY_BODY_06", 1).rows, [(7, 26)]);
    app.query("cat", 1);
    app.query("https://local/cat", 0);
    app.press("返回笔记属性");
    app.query("ONLY_COMMENT_06", 0);
}

#[component]
fn CardScopeFixture() -> impl IntoElement {
    let shell = Shell::new();
    let repeated = "cat ".repeat(225);
    let raw = format!("---\ntitle: {repeated}\n---\n\n[cat](https://local/cat)\n");
    let doc = shell.add_with_mode(
        NativeView::fixture(&raw),
        Some("scope.md".into()),
        Some(true),
    );
    shell.panel.set("folder".into());
    shell.search_query.set("cat".into());
    sidebar::attach(&shell, &doc);
    let run = || {
        let (snapshot, _) = doc.source.search_snapshot().unwrap();
        let (body, card) = sidebar::scan_ranges(&shell, &doc, snapshot.revision).unwrap();
        let (root, _) = doc.gate.find_rich_root().unwrap();
        Scan {
            snapshot,
            rich: Some(root),
            card,
            cached: None,
            pattern: Pattern {
                query: "cat".into(),
                options: Options::default(),
                regex: false,
                scopes: body,
            },
            anchor: 0,
            previous: false,
            viewport: 0..4,
            select_all: false,
            preview_limit: texzi_search::MAX_PREVIEWS,
        }
        .run(&AtomicBool::new(false), |_, _| {})
        .unwrap()
    };
    let all = run();
    assert_eq!(all.results.total, 226);
    assert_eq!(all.results.previews.len(), texzi_search::MAX_PREVIEWS);
    let (tail, _) = all
        .next(
            texzi_search::Navigation::NextAfter(225),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert!(all.subject.text.view(&tail.unwrap().range).is_some());

    // The default source caret at byte zero restores a real rich node selection.
    let range = doc.gate.recovery_selection().unwrap().ranges;
    let end = raw.find("\n---\n\n").unwrap() + 4;
    assert_eq!(range, [(0, end)]);
    sidebar_toggle(&shell, Toggle::Selection);
    assert_eq!(run().results.total, 225);
    let a = raw.find("cat").unwrap() + 4;
    let b = raw.find("[cat]").unwrap() + 1;
    let frozen = doc
        .source
        .freeze_search_scope(&[(b, b + 3), (a + 3, a)])
        .unwrap();
    shell.find_panel.scope.replace(Some(frozen));
    let bounded = run();
    assert_eq!(bounded.results.total, 2);
    let card_hit = bounded
        .subject
        .card()
        .unwrap()
        .card_hit(&bounded.results.previews[0])
        .unwrap();
    assert_eq!(card_hit.source_byte, a);
    assert!(
        bounded
            .subject
            .text
            .view(&bounded.results.previews[1])
            .is_some()
    );
    assert_eq!(
        doc.source.search_snapshot().unwrap().0.body.to_utf8(),
        raw.as_bytes()
    );
    text("card scope verified")
}

#[test]
fn sidebar_card_node_and_disjoint_source_selections_share_one_capped_index() {
    let size = Size::new(px(1000.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<CardScopeFixture>(|| ()));
    let mut verified = false;
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            verified |= batch.items.iter().any(|item| {
                matches!(item,
                MountItem::Text { text, .. } if text.visible_text() == "card scope verified")
            });
        }
    }
    assert!(verified);
}
