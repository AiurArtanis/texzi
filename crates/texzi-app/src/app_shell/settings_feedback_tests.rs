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
    static CARETS: RefCell<Option<Carets>> = const { RefCell::new(None) };
    static TEXT_ENGINE: DWriteTextEngine = DWriteTextEngine::default();
    static BOOKSHELF: Cell<bool> = const { Cell::new(false) };
}

#[component]
fn EmptyWorkbench() -> impl IntoElement {
    let shell = Shell::new();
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
    keys: Option<Arc<Keymap>>,
    change_count: u32,
    settings_scroll: Option<NodeId>,
    settings_categories_title: Option<NodeId>,
    tagged: HashMap<NodeId, String>,
    scroll_content: HashMap<NodeId, Size<Points>>,
    focus_commands: Vec<NodeId>,
    rich: Option<RichLayout>,
    plain_font: Option<f32>,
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
            keys: None,
            change_count: 0,
            settings_scroll: None,
            settings_categories_title: None,
            tagged: HashMap::new(),
            scroll_content: HashMap::new(),
            focus_commands: Vec::new(),
            rich: None,
            plain_font: None,
        };
        mounted.pump();
        mounted
    }

    fn pump(&mut self) {
        for _ in 0..8 {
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
                        MountItem::ViewProps { id, props } => {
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
            .unwrap_or_else(|| panic!("missing {label}"))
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

    fn draft_size(&mut self, value: &str) -> (NodeId, EventPayload) {
        self.press("设置");
        assert!(!self.labels.values().any(|label| label == "当前文件夹"));
        let name = settings::definition(settings::FONT_SIZE)["name"]
            .as_str()
            .unwrap();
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
        self.press("设置");
        let name = settings::definition(settings::FONT_SIZE)["name"]
            .as_str()
            .unwrap();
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

#[test]
fn switching_out_keeps_the_settings_scroller_until_the_tab_is_closed() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let mut mounted = Mounted::new(840.0, 1.5);
    mounted.press("设置");
    let original = mounted.settings_scroll.unwrap();
    let font = mounted.labeled("源码与代码字体");
    let initial_y = mounted.core.measure(font).unwrap().page.y.0;
    mounted
        .core
        .set_scroll_offset(original, point(px(0.0), px(110.0)), 0);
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
    let anchor = mounted.core.measure(theme).unwrap();
    let viewport = mounted.core.measure(scroller).unwrap();
    assert!(
        anchor.page.y.0 + anchor.frame.size.height.0 < viewport.page.y.0,
        "theme should be entirely above the viewport at offset {bottom}; theme {anchor:?}, viewport {viewport:?}"
    );

    mounted.press(&mounted.plain_tab());
    mounted.next_display_frame();
    assert_eq!(mounted.scroll_content[&scroller], content);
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
