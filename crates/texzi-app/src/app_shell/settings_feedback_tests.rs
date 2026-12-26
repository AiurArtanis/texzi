use super::*;
use nsh_base::editor::{EditorPosition, EditorRange, EditorSelection};
use nsh_core::{
    Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, ROOT_ID, TextEngine,
    element::{Environment, JsEvent, Root},
    keymap::{Keymap, Keystroke},
    platform::{Appearance, Os},
};
use nsh_platform_windows::DWriteTextEngine;
use std::collections::HashMap;

const PREFIX: &str = "字体探针 ABC ";
const SUFFIX: &str = "探针收尾";
const PLAIN_BODY: &str = "纯文本 ABC 探针";

fn body() -> String {
    format!("{PREFIX}{}{SUFFIX}", "中英 mixed 字体 ".repeat(18))
}

#[derive(Debug)]
struct Carets {
    source_rows: usize,
    source_line_height: f32,
    source_caret_y: f32,
    rich_caret_y: f32,
}

thread_local! {
    static RESET_HOST: Cell<Option<ElementRef>> = const { Cell::new(None) };
    static CARETS: RefCell<Option<Carets>> = const { RefCell::new(None) };
    static TEXT_ENGINE: DWriteTextEngine = DWriteTextEngine::default();
    static BOOKSHELF: Cell<bool> = const { Cell::new(false) };
}

#[component]
fn EmptyWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    RESET_HOST.set(Some(shell.draft_dialog_host));
    if BOOKSHELF.get() {
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
    }
    render_shell(shell)
}

#[component]
fn FeedbackFixture() -> impl IntoElement {
    let shell = Shell::new();
    shell
        .root
        .set(Some(PathBuf::from(r"C:\texzi-test\font-scope")));
    shell.add_with_mode(
        NativeView::fixture(PLAIN_BODY),
        Some(PathBuf::from("plain.txt")),
        Some(false),
    );
    let rich = shell.add_with_mode(
        NativeView::fixture(&body()),
        Some(PathBuf::from("type.md")),
        Some(true),
    );
    let source = shell.mount_split(&rich, false).unwrap();
    let caret_source = source.clone();
    let caret_rich = rich.clone();
    let initial_source = source.source.snapshot().unwrap();
    let initial_rich = rich.source.snapshot().unwrap();
    let probe = move |_: &()| {
        let api = caret_source.reference.api::<EditorApi>().unwrap();
        let range = EditorRange::new(
            EditorPosition::new(0, 0),
            EditorPosition::new(0, body().encode_utf16().count() as u32),
        );
        let rows = api.range_bounds(range);
        let caret = api.caret_bounds().unwrap();
        assert_eq!(
            api.selections(),
            [EditorSelection::caret(EditorPosition::new(0, 70))]
        );
        let rich_api = caret_rich.rich_reference.api::<RichEditorApi>().unwrap();
        assert_eq!(rich_api.selection().head, 71);
        let sample = Carets {
            source_rows: rows.len(),
            source_line_height: rows[0].bounds.size.height.0,
            source_caret_y: caret.bounds.origin.y.0 + api.scroll_offset().y.0,
            rich_caret_y: rich_api.viewport_caret_top().unwrap() + rich_api.scroll_top(),
        };
        let after_source = caret_source.source.snapshot().unwrap();
        let after_rich = caret_rich.source.snapshot().unwrap();
        assert_eq!(after_source.revision, initial_source.revision);
        assert_eq!(after_rich.revision, initial_rich.revision);
        CARETS.set(Some(sample));
    };
    let select_rich = move |_: &()| {
        rich.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_selection(71, 71);
        source
            .reference
            .api::<EditorApi>()
            .unwrap()
            .set_selections(vec![EditorSelection::caret(EditorPosition::new(0, 70))]);
    };
    let folder_more = shell.clone();
    let folder_reset = shell.clone();
    view()
        .size_full()
        .child(render_shell(shell))
        .child(
            nsh_base::button()
                .absolute()
                .accessibility_label("test.carets")
                .on_press(probe),
        )
        .child(
            nsh_base::button()
                .absolute()
                .accessibility_label("test.rich.select")
                .on_press(select_rich),
        )
        .child(
            nsh_base::button()
                .absolute()
                .accessibility_label("test.folder-font.apply")
                .on_press(move |_: &()| {
                    assert!(folder_more.settings.apply(
                        settings::FONT_SIZE,
                        folder_more.root.get().as_deref(),
                        Some(18.into())
                    ));
                }),
        )
        .child(
            nsh_base::button()
                .absolute()
                .accessibility_label("test.folder-font.reset")
                .on_press(move |_: &()| {
                    assert!(folder_reset.settings.apply(
                        settings::FONT_SIZE,
                        folder_reset.root.get().as_deref(),
                        None
                    ));
                }),
        )
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RichLayout {
    font: f32,
    line_height: f32,
    rows: usize,
}

struct Mounted {
    core: Core<DWriteTextEngine>,
    labels: HashMap<NodeId, String>,
    parents: HashMap<NodeId, NodeId>,
    roles: HashMap<NodeId, AccessibilityRole>,
    keys: Option<Arc<Keymap>>,
    change_count: u32,
    settings_scroll: Option<NodeId>,
    settings_categories_title: Option<NodeId>,
    tagged: HashMap<NodeId, String>,
    scroll_content: HashMap<NodeId, Size<Points>>,
    focus_commands: Vec<NodeId>,
    rich: Option<RichLayout>,
    plain_font: Option<f32>,
    first_lines: HashMap<NodeId, (String, f32)>,
}

impl Mounted {
    fn new(width: f32, dpi: f32) -> Self {
        Self::with_root(width, dpi, Root::new::<FeedbackFixture>(|| ()))
    }

    fn with_root(width: f32, dpi: f32, root: Root) -> Self {
        let window = size(px(width), px(620.0));
        let mut core = Core::new(DWriteTextEngine::default(), window);
        let dark = dpi > 1.0;
        core.set_appearance(if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        });
        core.set_environment(Environment {
            window,
            os: Os::Windows,
            pixel_ratio: dpi,
            dark,
            ..Default::default()
        });
        core.mount_root(&root);
        let mut mounted = Self {
            core,
            labels: HashMap::new(),
            parents: HashMap::new(),
            roles: HashMap::new(),
            keys: None,
            change_count: 0,
            settings_scroll: None,
            settings_categories_title: None,
            tagged: HashMap::new(),
            scroll_content: HashMap::new(),
            focus_commands: Vec::new(),
            rich: None,
            plain_font: None,
            first_lines: HashMap::new(),
        };
        mounted.pump();
        mounted
    }

    fn pump(&mut self) {
        self.pump_steps(8);
    }

    fn pump_steps(&mut self, steps: usize) {
        for _ in 0..steps {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => {
                            self.focus_commands.push(id);
                        }
                        MountItem::ScrollContent { id, size } => {
                            self.scroll_content.insert(id, size);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Remove { id } => {
                            self.parents.remove(&id);
                        }
                        MountItem::ViewProps { id, props } => {
                            self.roles.insert(id, props.accessibility.role);
                            if props.test_id.as_deref() == Some("texzi.settings.scroll") {
                                self.settings_scroll = Some(id);
                            }
                            if let Some(tag) = props.test_id.as_ref() {
                                self.tagged.insert(id, tag.to_string());
                            }
                            if let Some(label) = props.accessibility.label.as_ref() {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::Delete { id } => {
                            self.parents.remove(&id);
                            self.first_lines.remove(&id);
                            self.roles.remove(&id);
                            self.labels.remove(&id);
                            self.tagged.remove(&id);
                            self.scroll_content.remove(&id);
                            if self.settings_scroll == Some(id) {
                                self.settings_scroll = None;
                            }
                            if self.settings_categories_title == Some(id) {
                                self.settings_categories_title = None;
                            }
                        }
                        MountItem::Text { id, text, .. } if text.text == "设置分类" => {
                            self.settings_categories_title = Some(id);
                        }
                        MountItem::Text { text, .. } if text.text == PLAIN_BODY => {
                            self.plain_font = text.spans.first().map(|span| span.style.font_size.0);
                        }
                        MountItem::Text { text, layout, .. }
                            if text.text.starts_with(PREFIX) && text.text.ends_with(SUFFIX) =>
                        {
                            TEXT_ENGINE.with(|engine| {
                                let lines = engine.lines(&layout);
                                if let (Some(span), Some(line)) =
                                    (text.spans.first(), lines.first())
                                {
                                    self.rich = Some(RichLayout {
                                        font: span.style.font_size.0,
                                        line_height: line.height.0,
                                        rows: lines.len(),
                                    });
                                }
                            });
                        }
                        MountItem::Text {
                            id,
                            text,
                            content,
                            layout,
                        } => {
                            TEXT_ENGINE.with(|engine| {
                                if let Some(first) = engine.lines(&layout).first() {
                                    self.first_lines.insert(
                                        id,
                                        (
                                            text.visible_text().to_string(),
                                            content.origin.y.0 + first.y.0 + first.ascender.0,
                                        ),
                                    );
                                }
                            });
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        self.core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }

    fn labeled(&self, label: &str) -> NodeId {
        self.labels
            .iter()
            .find_map(|(&id, name)| (name == label).then_some(id))
            .unwrap_or_else(|| {
                panic!(
                    "missing {label}, mounted controls: {:?}",
                    self.labels.values()
                )
            })
    }

    fn tagged(&self, tag: &str) -> Option<NodeId> {
        self.tagged
            .iter()
            .find_map(|(&id, name)| (name == tag).then_some(id))
    }

    fn next_display_frame(&mut self) {
        self.core.run_frame(std::time::Instant::now());
        self.pump();
    }

    fn plain_tab(&self) -> String {
        self.labels
            .values()
            .find(|name| name.starts_with("plain.txt（"))
            .unwrap()
            .clone()
    }

    fn press(&mut self, label: &str) {
        let id = self.labeled(label);
        assert!(
            self.core
                .component_event(id, EventKind::Press, &EventPayload::None)
        );
        self.pump();
    }

    fn key(&mut self, key: &str) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let binding = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, false, false)
            .fired()
            .unwrap();
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        self.pump();
    }

    fn carets(&mut self) -> Carets {
        self.press("test.carets");
        CARETS.take().unwrap()
    }

    fn show_font_size(&mut self) -> &'static str {
        self.press("设置");
        let name = settings::definition(settings::FONT_SIZE)["name"]
            .as_str()
            .unwrap();
        // Interface Language precedes the font rows. On short viewports the
        // font size field and its reset button can be outside the mounted band.
        let scroll = self.settings_scroll.expect("General settings scroller");
        let viewport = self.core.measure(scroll).unwrap();
        let height = viewport.frame.size.height.0;
        let bottom = (self.scroll_content[&scroll].height.0 - height).max(0.0);
        let mut offset = 0.0_f32;
        loop {
            self.core
                .set_scroll_offset(scroll, point(px(0.0), px(offset)), 0);
            self.pump();
            if let Some((&node, _)) = self.labels.iter().find(|(_, label)| label.as_str() == name)
                && let Some(field) = self.core.measure(node)
            {
                let center = field.page.y.0 + field.frame.size.height.0 * 0.5;
                let target =
                    (offset + center - viewport.page.y.0 - height * 0.5).clamp(0.0, bottom);
                self.core
                    .set_scroll_offset(scroll, point(px(0.0), px(target)), 0);
                self.pump();
                break;
            }
            assert!(
                offset < bottom && height > 0.0,
                "{name} missing at scroll end"
            );
            offset = (offset + height * 0.75).min(bottom);
        }
        let field = self.labeled(name);
        let field = self.core.measure(field).unwrap();
        let viewport = self.core.measure(scroll).unwrap();
        assert!(
            field.page.y.0 >= viewport.page.y.0
                && field.page.y.0 + field.frame.size.height.0
                    <= viewport.page.y.0 + viewport.frame.size.height.0,
            "font field {field:?} is not visible in {viewport:?}"
        );
        name
    }

    fn draft_size(&mut self, value: &str) -> (NodeId, EventPayload) {
        let name = self.show_font_size();
        assert!(!self.labels.values().any(|label| label == "当前文件夹"));
        let field = self.labeled(name);
        self.change_count += 1;
        let value = EventPayload::Text {
            text: value.into(),
            count: self.change_count,
        };
        let before = self.rich;
        assert!(
            self.core
                .component_event(field, EventKind::ChangeText, &value)
        );
        self.pump();
        assert_eq!(self.rich, before, "a draft is not yet a preference change");
        (field, value)
    }

    fn commit_size(&mut self, value: &str, commit: EventKind) {
        let (field, value) = self.draft_size(value);
        let payload = if commit == EventKind::Blur {
            EventPayload::None
        } else {
            value
        };
        assert!(self.core.component_event(field, commit, &payload));
        self.pump();
        if commit == EventKind::Blur {
            self.next_display_frame();
        }
        self.press("设置");
    }

    fn reset_size(&mut self) {
        let name = self.show_font_size();
        self.press(&format!("重置{name}"));
        self.press("设置");
    }
}

#[test]
fn applying_font_size_reflows_the_live_rich_and_source_split() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    for dpi in [1.0, 1.5] {
        let mut mounted = Mounted::new(860.0, dpi);
        mounted.press("test.rich.select");
        let default_carets = mounted.carets();
        mounted.commit_size("12", EventKind::SubmitEditing);
        let small = mounted.rich.unwrap();
        let small_carets = mounted.carets();
        mounted.commit_size("24", EventKind::Blur);
        let large = mounted.rich.unwrap();
        let large_carets = mounted.carets();
        eprintln!("DPR {dpi}: {small:?} / {small_carets:?} -> {large:?} / {large_carets:?}");
        assert_eq!((small.font, large.font), (12.0, 24.0));
        assert!(large.line_height > small.line_height);
        assert!(large.rows > small.rows, "{small:?} -> {large:?}");
        assert!(large_carets.source_rows > small_carets.source_rows);
        assert!(large_carets.source_line_height > small_carets.source_line_height);
        assert!(large_carets.source_caret_y > small_carets.source_caret_y);
        assert!(large_carets.rich_caret_y > small_carets.rich_caret_y);
        mounted.press("test.folder-font.apply");
        assert_eq!(mounted.rich.unwrap().font, 18.0);
        let folder = mounted.carets();
        mounted.commit_size("12", EventKind::SubmitEditing);
        assert_eq!(mounted.rich.unwrap().font, 18.0);
        assert_eq!(
            mounted.carets().source_line_height,
            folder.source_line_height
        );
        mounted.press("test.folder-font.reset");
        assert_eq!(mounted.rich.unwrap().font, 12.0);
        assert_eq!(
            mounted.carets().source_line_height,
            small_carets.source_line_height
        );
        mounted.draft_size("20");
        let primary_tab = mounted
            .labels
            .values()
            .find(|name| name.starts_with("编辑组 1：") && name.contains("type.md"))
            .unwrap()
            .clone();
        mounted.press(&primary_tab);
        assert_eq!(mounted.rich.unwrap().font, 20.0);
        mounted.draft_size("22");
        mounted.key("ctrl+pageup");
        assert_eq!(mounted.rich.unwrap().font, 22.0);
        mounted.draft_size("2");
        mounted.key("ctrl+pageup");
        assert_eq!(mounted.rich.unwrap().font, 22.0);
        mounted.reset_size();
        assert_eq!(mounted.rich.unwrap().font, font_size("richBody"));
        assert_eq!(
            mounted.carets().source_line_height,
            default_carets.source_line_height
        );
        mounted.commit_size("22", EventKind::SubmitEditing);
        mounted.press(&mounted.plain_tab());
        assert_eq!(mounted.plain_font, Some(22.0));
    }
}

#[test]
fn settings_category_switch_keeps_first_and_settled_baselines() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut failures = Vec::new();
    for bookshelf in [false, true] {
        BOOKSHELF.set(bookshelf);
        let mut ui = Mounted::with_root(960.0, 1.0, Root::new::<EmptyWorkbench>(|| ()));
        let window = size(px(960.0), px(640.0));
        ui.core.set_viewport(window);
        ui.core.set_environment(Environment {
            window,
            os: Os::Windows,
            pixel_ratio: 1.25,
            ..Default::default()
        });
        ui.pump();
        for (button, titles) in [
            ("设置", &["界面语言"][..]),
            (
                "文件与恢复",
                &["新文件默认编码", "新文件默认换行", "自动保存"][..],
            ),
            ("应用日志", &[][..]),
            ("展开日志明细", &[][..]),
            ("编辑器", &["UI 字体", "编辑器正文字体", "等宽代码字体"][..]),
        ] {
            let id = ui.labeled(button);
            assert!(
                ui.core
                    .component_event(id, EventKind::Press, &EventPayload::None)
            );
            for phase in ["first", "settled"] {
                if phase == "first" {
                    ui.pump_steps(1);
                } else {
                    ui.pump();
                    ui.next_display_frame();
                }
                let line = |label: &str, from: f32| {
                    ui.first_lines
                        .iter()
                        .filter_map(|(id, (name, offset))| {
                            if name != label {
                                return None;
                            }
                            let m = ui.core.measure(*id)?;
                            (m.page.y.0 >= from).then_some(m.page.y.0 + offset)
                        })
                        .min_by(f32::total_cmp)
                        .unwrap_or_else(|| panic!("missing {label} in {button} {phase}"))
                };
                for &title in titles {
                    let y = line(title, 0.0);
                    assert!(
                        ui.first_lines
                            .values()
                            .all(|(name, _)| !name.starts_with("来源 ·"))
                    );
                    let reset = line("重置此项", y - 30.0);
                    eprintln!("bookshelf={bookshelf} {phase} {title} y={y} reset={reset}");
                    if (y - reset).abs() > 1.0 {
                        failures.push((bookshelf, phase, title));
                    }
                }
            }
        }
        let reset = ui.labeled("重置UI 字体");
        assert_eq!(ui.roles[&reset], AccessibilityRole::Button);
        let bounds = ui.core.measure(reset).unwrap();
        let page_position = point(
            bounds.page.x + bounds.frame.size.width * 0.5,
            bounds.page.y + bounds.frame.size.height * 0.5,
        );
        super::reading_column_tests::inspect(&mut ui.core, move || {
            let host = RESET_HOST.take().unwrap();
            drop(host.press_at(nsh_core::PressEvent {
                page_position,
                clicks: 1,
                ..Default::default()
            }));
        });
        let _ = ui.core.commit();
        let mut events = Vec::new();
        ui.core.take_events(&mut events);
        let mut presses = events.into_iter().filter_map(|e| match e {
            JsEvent::Event(id, EventKind::Press, payload) => Some((id, payload)),
            _ => None,
        });
        let (node, payload) = presses.next().expect("reset hit");
        assert!(presses.next().is_none());
        assert_eq!(node, reset);
        assert!(ui.core.component_event(node, EventKind::Press, &payload));
        ui.pump();
    }
    BOOKSHELF.set(false);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn settings_keeps_the_workspace_sidebar_and_places_categories_inside_the_paper() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    for bookshelf in [false, true] {
        BOOKSHELF.set(bookshelf);
        let mut mounted = Mounted::with_root(1100.0, 1.0, Root::new::<EmptyWorkbench>(|| ()));
        let sidebar = mounted.tagged("texzi.workspace.sidebar").unwrap();
        let rail = mounted.labeled("资源管理器");
        mounted.press("设置");
        let paper = mounted.tagged("texzi.settings.paper").unwrap();
        let settings_scroll = mounted.settings_scroll.unwrap();
        mounted.press("设置");
        assert_eq!(mounted.tagged("texzi.settings.paper"), Some(paper));
        assert_eq!(mounted.settings_scroll, Some(settings_scroll));
        let category_title = mounted.settings_categories_title.unwrap();
        let sidebar_bounds = mounted.core.measure(sidebar).unwrap();
        let paper_bounds = mounted.core.measure(paper).unwrap();
        let title_bounds = mounted.core.measure(category_title).unwrap();
        let scroll_bounds = mounted.core.measure(settings_scroll).unwrap();
        assert!(
            paper_bounds.page.x.0 >= sidebar_bounds.page.x.0 + sidebar_bounds.frame.size.width.0
        );
        assert!(title_bounds.page.x.0 >= paper_bounds.page.x.0);
        assert!(title_bounds.page.x.0 + title_bounds.frame.size.width.0 <= scroll_bounds.page.x.0);
        assert_eq!(mounted.tagged("texzi.workspace.sidebar"), Some(sidebar));
        assert_eq!(mounted.labeled("资源管理器"), rail);

        // The window is wide enough for a dock, but the settings paper is not
        // wide enough for two columns while that dock is open.
        mounted.core.set_viewport(size(px(760.0), px(620.0)));
        mounted.pump();
        let paper_bounds = mounted.core.measure(paper).unwrap();
        assert!(paper_bounds.frame.size.width.0 < metric("settingsStackBelow"));
        assert!(mounted.settings_categories_title.is_none());
        assert_eq!(mounted.settings_scroll, Some(settings_scroll));
        assert_eq!(mounted.tagged("texzi.workspace.sidebar"), Some(sidebar));

        mounted.press("关闭设置标签");
        assert!(mounted.settings_scroll.is_none());
        assert_eq!(mounted.tagged("texzi.workspace.sidebar"), Some(sidebar));
    }
}

#[test]
fn the_compact_explorer_drawer_stays_open_when_settings_becomes_active() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    BOOKSHELF.set(false);
    let mut mounted = Mounted::with_root(470.0, 1.0, Root::new::<EmptyWorkbench>(|| ()));
    let consumes_editing_escape = |mounted: &Mounted| {
        mounted
            .keys
            .as_ref()
            .unwrap()
            .find_at(
                ROOT_ID,
                Keystroke::parse_with("escape", false).unwrap(),
                true,
                false,
                false,
            )
            .consumed()
    };
    mounted.press("资源管理器");
    let drawer = mounted.tagged("texzi.workspace.sidebar").unwrap();
    assert!(consumes_editing_escape(&mounted));
    mounted.press("设置");
    let settings_scroll = mounted.settings_scroll.unwrap();
    assert_eq!(mounted.tagged("texzi.workspace.sidebar"), Some(drawer));
    assert!(
        !consumes_editing_escape(&mounted),
        "settings text inputs own Escape"
    );
    mounted.key("escape");
    assert!(mounted.tagged("texzi.workspace.sidebar").is_none());
    assert_eq!(mounted.settings_scroll, Some(settings_scroll));
    mounted.press("资源管理器");
    assert!(mounted.tagged("texzi.workspace.sidebar").is_some());
    assert_eq!(mounted.settings_scroll, Some(settings_scroll));
    mounted.press("关闭设置标签");
    assert!(mounted.settings_scroll.is_none());
    assert!(mounted.tagged("texzi.workspace.sidebar").is_some());
    assert!(consumes_editing_escape(&mounted));
}

#[test]
fn settings_and_ordinary_tab_actions_keep_the_folder_search_input_mounted() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let mut mounted = Mounted::new(1100.0, 1.0);
    mounted.key("ctrl+shift+f");
    let search = mounted.labeled("文件夹搜索文字");
    mounted.press("设置");
    let scroll = mounted.settings_scroll.unwrap();
    let settings_search = mounted.labeled("搜索设置");
    assert_eq!(mounted.labeled("文件夹搜索文字"), search);

    mounted.next_display_frame();
    mounted.focus_commands.clear();
    mounted.key("ctrl+pageup");
    assert!(
        mounted
            .focus_commands
            .last()
            .is_some_and(|id| *id != settings_search)
    );
    mounted.key("ctrl+pagedown");
    assert_eq!(mounted.focus_commands.last(), Some(&settings_search));
    assert_eq!(mounted.settings_scroll, Some(scroll));
    assert_eq!(mounted.labeled("文件夹搜索文字"), search);
    mounted.press("关闭设置标签");
    assert!(mounted.settings_scroll.is_none());
    assert_eq!(mounted.labeled("文件夹搜索文字"), search);
}

thread_local! {
    static JOIN_SHELL: Cell<Option<Rc<Shell>>> = const { Cell::new(None) };
}

#[component]
fn SettingsJoinFixture() -> impl IntoElement {
    let shell = Shell::new();
    shell.add_with_mode(NativeView::fixture(PLAIN_BODY), None, Some(false));
    JOIN_SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

#[test]
fn the_settings_tab_context_menu_splits_only_after_selecting_the_direction() {
    use super::reading_column_tests::inspect;
    use nsh_core::{ContextMenuEvent, PressEvent, input::context_menu_anchor};

    fn unique(ui: &Mounted, label: &str, role: AccessibilityRole) -> NodeId {
        let mut found = ui.labels.iter().filter_map(|(&id, name)| {
            (name == label && ui.roles.get(&id) == Some(&role) && ui.core.measure(id).is_some())
                .then_some(id)
        });
        let id = found.next().unwrap_or_else(|| {
            panic!(
                "missing {label}, mounted controls: {:?}",
                ui.labels.values()
            )
        });
        assert!(found.next().is_none(), "duplicate {label}");
        id
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut ui = Mounted::with_root(1200.0, 1.0, Root::new::<SettingsJoinFixture>(|| ()));
    let shell = JOIN_SHELL.take().unwrap();
    use nsh_core::desktop::{WindowMode, WindowPlacement, WindowState};
    let size = size(px(1200.), px(620.));
    let bounds = Bounds::new(Point::default(), size);
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.focused = true;
    ui.core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        window_state: Some(window),
        ..Default::default()
    });
    ui.pump();
    let check = |ui: &mut Mounted, pane: Option<tab_drag::Edge>| {
        let s = shell.clone();
        inspect(&mut ui.core, move || {
            assert!(s.settings_active());
            assert_eq!(s.settings_pane.get(), pane);
            assert!(s.split.get().is_none());
            s.primary().unwrap().body.node()
        })
    };
    ui.press("设置");
    let tab = unique(&ui, "设置标签", AccessibilityRole::Button);
    ui.press("设置标签");
    ui.next_display_frame();
    let search = ui.labeled("搜索设置");
    let scroll = ui.settings_scroll.unwrap();
    for cancel in [true, false] {
        check(&mut ui, None);
        assert_eq!(unique(&ui, "设置标签", AccessibilityRole::Button), tab);
        // The accessible button is inside the context-menu trigger. Walk up
        // to the nearest listener just as Windows show_context_menu does.
        let mut trigger = tab;
        while !ui.core.listens(trigger, EventKind::ContextMenu) {
            trigger = ui.parents[&trigger];
        }
        let rect = ui.core.measure(trigger).unwrap();
        let gates = inspect(&mut ui.core, {
            let s = shell.clone();
            move || {
                (
                    tab_actions::interactions_blocked(&s),
                    tab_actions::split_available(&s, tab_actions::Target::Settings),
                )
            }
        });
        eprintln!(
            "cancel={cancel} tab={tab} trigger={trigger} size={:?} blocked/available={gates:?}",
            rect.frame.size
        );
        let anchor = context_menu_anchor(rect.frame.size, false);
        let event = ContextMenuEvent::new(anchor, rect.page + anchor, Default::default(), None);
        assert!(ui.core.component_event(
            trigger,
            EventKind::ContextMenu,
            &EventPayload::ContextMenu(event)
        ));
        ui.pump();
        for (&id, &role) in &ui.roles {
            if matches!(role, AccessibilityRole::Menu | AccessibilityRole::Menuitem)
                || ui.labels.get(&id).is_some_and(|s| s.contains("拆分"))
            {
                eprintln!(
                    "menu id={id} role={role:?} label={:?} size={:?}",
                    ui.labels.get(&id),
                    ui.core.measure(id).map(|r| r.frame.size)
                );
            }
        }
        check(&mut ui, None);
        assert_eq!(gates, (false, true));
        let item = unique(&ui, "左右拆分", AccessibilityRole::Menuitem);
        assert!(ui.core.listens(item, EventKind::Press));
        if cancel {
            let popup = ui
                .roles
                .iter()
                .find_map(|(&id, &role)| {
                    (role == AccessibilityRole::Menu && ui.core.listens(id, EventKind::Cancel))
                        .then_some(id)
                })
                .unwrap();
            assert!(
                ui.core
                    .component_event(popup, EventKind::Cancel, &EventPayload::None)
            );
            ui.pump();
            ui.next_display_frame();
            assert!(ui.core.measure(item).is_none());
            continue;
        }
        ui.focus_commands.clear();
        let b = ui.core.measure(item).unwrap();
        let position = point(b.frame.size.width * 0.5, b.frame.size.height * 0.5);
        assert!(ui.core.component_event(
            item,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                position,
                page_position: b.page + position,
                clicks: 1,
                ..Default::default()
            })
        ));
        ui.pump();
        ui.next_display_frame();
        let body = check(&mut ui, Some(tab_drag::Edge::Right)).unwrap();
        assert_eq!(ui.settings_scroll, Some(scroll));
        assert_eq!(ui.focus_commands.last(), Some(&search));
        let left = ui.core.measure(body).unwrap();
        let right = ui.core.measure(scroll).unwrap();
        assert!(left.frame.size.width.0 > 0. && right.frame.size.width.0 > 0.);
        assert!(left.page.x + left.frame.size.width <= right.page.x);
        eprintln!(
            "settings tab={tab} trigger={trigger} item={item} left={:?} right={:?} focus={search}",
            left.frame, right.frame
        );
    }
}

#[test]
fn joining_from_the_document_releases_the_settings_pane_and_keeps_its_tab() {
    use super::reading_column_tests::inspect;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut ui = Mounted::with_root(1200.0, 1.0, Root::new::<SettingsJoinFixture>(|| ()));
    let shell = JOIN_SHELL.take().unwrap();
    let access = |ui: &mut Mounted, action: fn(&Rc<Shell>)| {
        let shell = shell.clone();
        inspect(&mut ui.core, move || shell.owner.run(|| action(&shell)));
        ui.pump();
    };
    let (original, before) = inspect(&mut ui.core, {
        let shell = shell.clone();
        move || {
            let doc = shell.primary().unwrap();
            let before = doc.source.snapshot().unwrap();
            (doc, before)
        }
    });
    access(&mut ui, |s| {
        let state = serde_json::from_value(serde_json::json!({
            "folder_scope": false, "category": "常用", "query": "字体", "target": null,
            "drafts": {(settings::FONT_SIZE): "23"}, "focus": null,
            "selection": null, "scroll_y": 42.0
        }))
        .unwrap();
        assert!(s.settings_view.receive_handoff(&state, None));
        s.show_settings();
    });
    let scroll = ui.settings_scroll.unwrap();
    access(&mut ui, |s| {
        s.request_tab_split(tab_actions::Target::Settings, tab_drag::Edge::Right)
    });
    access(&mut ui, |s| {
        assert!(s.settings_active());
        assert!(s.settings_blocks_command("texzi.group.joinAll"));
        s.run("texzi.group.joinAll");
        assert_eq!(s.settings_pane.get(), Some(tab_drag::Edge::Right));
        assert!(s.settings_active());
        s.body_focused(&s.primary().unwrap(), false, false);
    });
    let width = |ui: &Mounted| {
        ui.core
            .measure(ui.tagged("texzi.editor.reading-column").unwrap())
            .unwrap()
            .frame
            .size
            .width
    };
    let split_width = width(&ui);
    access(&mut ui, |s| {
        assert_eq!(s.settings_tab.get(), SettingsTab::Inactive);
        s.run("texzi.group.joinAll");
        assert!(
            s.settings_pane.get().is_none(),
            "settings still owns the second column"
        );
        assert_eq!(s.settings_tab.get(), SettingsTab::Inactive);
    });
    assert!(width(&ui) > split_width);
    ui.press("设置标签");
    assert_eq!(ui.settings_scroll, Some(scroll));
    inspect(&mut ui.core, move || {
        assert!(shell.settings_active());
        let state = serde_json::to_value(shell.settings_view.handoff(None).unwrap().0).unwrap();
        assert_eq!(state["query"], "字体");
        assert_eq!(state["drafts"][settings::FONT_SIZE], "23");
        assert_eq!(state["scroll_y"], 42.0);
        assert_eq!(
            shell.settings.effective(settings::FONT_SIZE, None).0,
            serde_json::json!(16)
        );
        let current = shell.primary().unwrap();
        assert!(Rc::ptr_eq(&current, &original));
        let after = current.source.snapshot().unwrap();
        assert_eq!(after.revision, before.revision);
        assert_eq!(after.rope.to_string(), before.rope.to_string());
        shell.request_tab_split(tab_actions::Target::Settings, tab_drag::Edge::Right);
        assert_eq!(shell.settings_pane.get(), Some(tab_drag::Edge::Right));
    });
}

#[test]
fn switching_out_keeps_the_settings_scroller_until_the_tab_is_closed() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let mut mounted = Mounted::new(840.0, 1.5);
    mounted.press("设置");
    let original = mounted.settings_scroll.unwrap();
    // UI zoom now occupies the previous font row. Bring font size into
    // the mounted band before measuring the original 110 DIP scroll.
    mounted
        .core
        .set_scroll_offset(original, point(px(0.), px(110.)), 0);
    mounted.pump();
    let font = mounted.labeled("编辑器字号");
    let initial_y = mounted.core.measure(font).unwrap().page.y.0;
    mounted
        .core
        .set_scroll_offset(original, point(px(0.0), px(220.0)), 0);
    mounted.pump();
    let scrolled_y = mounted.core.measure(font).unwrap().page.y.0;
    assert!((initial_y - scrolled_y - 110.0).abs() < 0.01);
    mounted.press(&mounted.plain_tab());
    mounted.press("设置标签");
    assert_eq!(mounted.settings_scroll, Some(original));
    assert!((mounted.core.measure(font).unwrap().page.y.0 - scrolled_y).abs() < 0.01);
    mounted.key("ctrl+pagedown");
    mounted.press("设置标签");
    assert!((mounted.core.measure(font).unwrap().page.y.0 - scrolled_y).abs() < 0.01);
    mounted.core.set_viewport(size(px(470.0), px(540.0)));
    mounted.pump();
    assert_eq!(mounted.settings_scroll, Some(original));
    mounted.press("关闭设置标签");
    assert_eq!(mounted.settings_scroll, None);
    mounted.press("设置");
    assert_ne!(mounted.settings_scroll.unwrap(), original);
}

#[test]
fn returning_to_settings_keeps_the_scroll_position_after_an_appearance_deep_link() {
    use nsh_core::desktop::{WindowMode, WindowPlacement, WindowState};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let mut mounted = Mounted::new(760.0, 1.5);
    let bounds = Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(760.0), px(440.0)),
    };
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.visible = true;
    window.focused = true;
    mounted.core.set_environment(Environment {
        window: bounds.size,
        window_state: Some(window),
        pixel_ratio: 1.5,
        dark: true,
        os: Os::Windows,
        ..Default::default()
    });
    mounted.core.set_viewport(bounds.size);
    mounted.pump();
    mounted.key("ctrl+[");
    mounted.key("ctrl+,");
    mounted.next_display_frame();
    let scroller = mounted.settings_scroll.unwrap();
    let theme = mounted.labeled("主题");
    assert_eq!(mounted.focus_commands.last(), Some(&theme));
    let content = mounted.scroll_content[&scroller];
    let visible = mounted.core.measure(scroller).unwrap().frame.size;
    let bottom = (content.height.0 - visible.height.0).max(0.0);
    mounted
        .core
        .set_scroll_offset(scroller, point(px(0.0), px(bottom)), 0);
    mounted.pump();
    let laid_out = mounted.scroll_content[&scroller];
    eprintln!("appearance initial={content:?} scrolled={laid_out:?} bottom={bottom}");
    let anchor = mounted.core.measure(theme).unwrap();
    let viewport = mounted.core.measure(scroller).unwrap();
    assert!(
        anchor.page.y.0 + anchor.frame.size.height.0 < viewport.page.y.0,
        "theme should be entirely above the viewport at offset {bottom}; theme {anchor:?}, viewport {viewport:?}"
    );

    mounted.press(&mounted.plain_tab());
    mounted.next_display_frame();
    assert_eq!(mounted.scroll_content[&scroller], laid_out);
    assert_eq!(mounted.core.measure(scroller).unwrap().frame.size, visible);
    mounted.focus_commands.clear();
    mounted.press("设置标签");
    assert_eq!(mounted.settings_scroll, Some(scroller));
    assert_eq!(mounted.core.measure(theme).unwrap().page.y, anchor.page.y);
    mounted.next_display_frame();
    assert_eq!(mounted.core.measure(theme).unwrap().page.y, anchor.page.y);
    let search = mounted.labeled("搜索设置");
    assert_eq!(mounted.focus_commands.last(), Some(&search));
    assert!(!mounted.focus_commands.contains(&theme));

    mounted.focus_commands.clear();
    mounted.key("ctrl+,");
    mounted.next_display_frame();
    assert_eq!(mounted.focus_commands.last(), Some(&theme));
}
