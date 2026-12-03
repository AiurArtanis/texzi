//! Application shell. Native menus and the palette share command identities.
mod draft_close;
pub(crate) mod find_panel;
mod frontmatter_card;
mod fullscreen_zen;
mod goto_line;
mod language_picker;
mod large_file;
mod line_endings;
mod rich_block_menu;
mod rich_equation;
#[cfg(test)]
mod rich_form_tests;
mod rich_slash;
mod rich_slash_insert;
mod save_status;
#[cfg(test)]
mod settings_feedback_tests;
mod sidebar_search;
#[path = "source_highlight.rs"]
mod source_highlight;
mod split_tabs;
mod splitter;
#[cfg(test)]
mod spotlight_tests;
mod table_hud;
mod text_transform_panel;
mod title_menu;
mod toolbox;
mod wiki_navigation;
mod zen_count;
use crate::editor_owner::SaveError;
use crate::native_menu::{MenuGroup, SHELL_SHORTCUTS};
use crate::settings;
use crate::workspace::{StartupLaunchRequest, StartupMode, resolve_workspace_root};
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use large_file::{LARGE_BYTES, LargeFile};
use nsh_base::{
    editor::{Editor, EditorApi, EditorCommand, ExternalDocument},
    rich_editor::view::RichEditorApi,
};
use nsh_core::{
    AccessibilityRole, EllipsizeMode, PointerEvents,
    desktop::{WindowAttributes, WindowMode},
    element::{
        Composition, ImageSrc,
        desktop::{MenuItem, WindowRef, current_window, popup_menu_at},
        image, input, scroll, svg,
    },
    file_dialog::{OpenDialog, SaveDialog},
    geometry::point,
    platform::Appearance,
    prelude::*,
};
use sidebar_search::{Flags as SearchFlags, panel as folder_search_panel};
use std::os::windows::fs::MetadataExt;
use std::{
    cell::{Cell, RefCell},
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[path = "auto_save.rs"]
mod auto_save;
#[path = "minimap.rs"]
mod minimap;
#[path = "session_recovery.rs"]
mod session_recovery;
#[path = "settings_view.rs"]
mod settings_view;

use crate::origami::{
    CONTROL_STATES, INPUT_FOCUS_WITHIN, border_width, center_action, color, current_color,
    font_size, form_input, input_focus, local_glass_description, local_glass_surface,
    local_glass_surface_when, metric, shell_border, shell_divider,
};
const TITLE_ICON_WIDTH: f32 = 42.0;
const TITLE_MENU_WIDTH: f32 = 50.0;
const TITLE_SEARCH_GAP: f32 = 10.0;
const TITLE_DRAG_MIN: f32 = 18.0;
const SPOTLIGHT_LABEL: &str = "搜索文件、命令或设置";
const NO_PAGED_PREVIEW: &str = "当前文档没有可用的只读分页入口。";

#[derive(Clone, PartialEq)]
struct SearchHit {
    path: PathBuf,
    line: usize,
    column: usize,
    text: String,
    matched: Range<usize>,
    source_match: Range<usize>,
    stamp: Option<Arc<sidebar_search::FileStamp>>,
}

#[derive(Clone, PartialEq)]
struct OpenedFolderMatch {
    second: bool,
    document: u64,
    revision: u64,
    range: nsh_base::editor::EditorRange,
}

#[derive(Clone, PartialEq, Default)]
struct SearchStatus {
    summary: String,
    counts: String,
    budget: String,
    detail: String,
}

impl From<String> for SearchStatus {
    fn from(summary: String) -> Self {
        Self {
            summary,
            ..Self::default()
        }
    }
}

impl From<&str> for SearchStatus {
    fn from(summary: &str) -> Self {
        summary.to_owned().into()
    }
}

impl SearchStatus {
    fn quick(
        report: &crate::quick_open::ScanReport,
        limits: crate::quick_open::ScanLimits,
    ) -> Self {
        let completion = if report.cancelled {
            "扫描已取消"
        } else {
            "扫描结束"
        };
        let summary = if report.limited {
            format!("{completion} · 结果不完整")
        } else {
            completion.to_owned()
        };
        let counts = format!(
            "{} 个候选 · 检查 {} · 跳过 {}",
            report.files.len(),
            report.scanned,
            report.skipped,
        );
        let budget = format!(
            "上限 {} 项、{} 个文件候选。",
            limits.max_entries, limits.max_files
        );
        let mut detail = String::from("不跟随链接。");
        if !report.errors.is_empty() {
            detail.push('\n');
            detail.push_str(&report.errors.join("\n"));
        }
        if report.errors_omitted > 0 {
            detail.push_str(&format!("\n另有 {} 个错误未展开。", report.errors_omitted));
        }
        Self {
            summary,
            counts,
            budget,
            detail,
        }
    }
}

const FOLDER_SEARCH_ENTRIES: usize = 2000;
const FOLDER_SEARCH_HITS: usize = 200;
const FOLDER_SEARCH_BYTES: usize = 1024 * 1024;

#[derive(Default)]
struct SearchReport {
    failure: Option<String>,
    hits: Vec<SearchHit>,
    scanned: usize,
    skipped: usize,
    limited: bool,
    cancelled: bool,
    errors: Vec<String>,
}

impl SearchReport {
    fn skip(&mut self, path: &Path, error: std::io::Error) {
        self.skipped += 1;
        if self.errors.len() < 20 {
            self.errors.push(format!("{}：{error}", path.display()));
        }
    }
    fn status(&self) -> SearchStatus {
        let completion = if self.cancelled {
            "已取消"
        } else {
            "搜索完成"
        };
        let mut summary = self
            .failure
            .clone()
            .unwrap_or_else(|| format!("{completion} · 命中 {} 处", self.hits.len()));
        if self.limited {
            summary.push_str(" · 结果不完整");
        }
        let counts = format!(
            "已读 {} 个 UTF-8 文本 · 跳过 {} 项",
            self.scanned, self.skipped
        );
        let budget = format!(
            "上限 {FOLDER_SEARCH_ENTRIES} 项 · {FOLDER_SEARCH_HITS} 处 · {} MiB/文件",
            FOLDER_SEARCH_BYTES / (1024 * 1024)
        );
        let mut detail =
            String::from("已读统计仅含 UTF-8 文本。跳过链接、非 UTF-8、二进制、大文件及不可读项。");
        if !self.errors.is_empty() {
            detail.push('\n');
            detail.push_str(&self.errors.join("\n"));
        }
        SearchStatus {
            summary,
            counts,
            budget,
            detail,
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn display_path(path: &Path) -> String {
    let value = path.to_string_lossy();
    if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        value.strip_prefix(r"\\?\").unwrap_or(&value).to_owned()
    }
}

fn save_path_dialog(original: Option<&Path>, save_as: bool) -> SaveDialog {
    let mut dialog = SaveDialog::new().title(if save_as || original.is_some() {
        "另存为新文件"
    } else {
        "保存新文件"
    });
    if let Some(path) = original {
        if let Some(parent) = path.parent() {
            dialog = dialog.directory(parent);
        }
        if let Some(stem) = path.file_stem() {
            let extension = path
                .extension()
                .map(|ext| format!(".{}", ext.to_string_lossy()))
                .unwrap_or_default();
            dialog = dialog.file_name(format!("{}-副本{extension}", stem.to_string_lossy()));
        }
    }
    nsh_platform_windows::with_document_save_types(dialog)
}

async fn original_save_alias(
    original: &Path,
    destination: &Path,
) -> Option<Arc<texzi_document::files::save::OriginalSaveAlias>> {
    // Windows may return another spelling of the same path, such as an
    // 8.3 parent directory. Pin the original and verify its identity.
    if original == destination {
        return None;
    }
    let original = original.to_owned();
    let destination = destination.to_owned();
    blocking(move || {
        texzi_document::files::save::OriginalSaveAlias::pin(&original, &destination)
            .ok()
            .map(Arc::new)
    })
    .await
    .ok()
    .flatten()
}

struct Document {
    id: u64,
    path: Signal<Option<PathBuf>>,
    language_mode: Signal<source_highlight::LanguageMode>,
    source: Rc<NativeView>,
    gate: Rc<ModeGate>,
    large: Option<Rc<LargeFile>>,
    reference: ComponentRef<Editor>,
    source_editor_laid_out: Signal<bool>,
    editing_focus: Signal<Option<bool>>,
    rich_reference: ComponentRef<nsh_base::rich_editor::view::RichEditor>,
    controls: RichControlSet,
    frontmatter: frontmatter_card::State,
    wrap: Signal<Option<bool>>,
    tab_size: Signal<Option<u32>>,
    retained_scroll: Signal<Option<(bool, f32, f32)>>,
    auto_save: Rc<auto_save::State>,
    pending_mode: Signal<Option<bool>>,
    import_complete: Cell<bool>,
    body: ElementRef,
}
impl Document {
    fn editable_body_ready(&self) -> bool {
        self.large.is_none()
    }

    fn needs_close_confirmation(&self) -> bool {
        self.large.as_ref().map_or_else(
            || self.source.is_dirty().unwrap_or(true),
            |large| large.restored_draft.get().is_some(),
        )
    }

    fn source_wrap_limited(&self) -> bool {
        self.source.track();
        !source_highlight::eligible_size(
            self.source.disk_len(),
            self.source
                .current_body()
                .map_or(0, |body| body.len_bytes()),
        )
    }

    fn source_language(&self) -> Option<source_highlight::SourceLanguage> {
        let mode = self.language_mode.get();
        self.path.with(|path| mode.effective(path.as_deref()))
    }

    fn source_syntax(&self) -> &'static str {
        self.source_language()
            .filter(|_| !self.source_wrap_limited())
            .map_or("plaintext", |language| language.highlight_language)
    }

    fn displayed_rich(&self) -> bool {
        self.gate.rich_mode.get()
    }

    fn is_markdown(&self) -> bool {
        self.source_language() == Some(source_highlight::MARKDOWN)
    }

    fn viewport_caret_top(&self) -> Option<f32> {
        if self.gate.rich_mode.get() {
            self.rich_reference
                .api::<RichEditorApi>()?
                .viewport_caret_top()
        } else {
            self.reference.api::<EditorApi>()?.viewport_caret_top()
        }
    }

    fn trace_mode_view(&self, phase: &str) {
        let rich = self.gate.rich_mode.get();
        let (position, scroll) = if rich {
            (
                self.gate.rich_cursor_status(),
                self.rich_reference
                    .api::<RichEditorApi>()
                    .map(|api| api.scroll_top()),
            )
        } else {
            (
                self.source.cursor_status(),
                self.reference
                    .api::<EditorApi>()
                    .map(|api| api.scroll_offset().y.0),
            )
        };
        log::info!(
            "TEXZI_MODE_VIEW phase={phase} rich={rich} position={position:?} scroll={scroll:?} caret_top={:?}",
            self.viewport_caret_top(),
        );
    }

    fn name(&self) -> String {
        self.path.with(|path| {
            path.as_deref()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("未命名-{}", self.id))
        })
    }
}

async fn wait_for_editor_frame(reference: ElementRef) -> bool {
    // The first task runs after this turn's mount, allowing the ref to point
    // to the new element before observing native presentations.
    if run_on_main_thread(|| ()).await.is_err() {
        return false;
    }
    let Some(node) = reference.node() else {
        return false;
    };
    let Ok(Some((baseline, _))) =
        run_on_main_thread(move || nsh_platform_windows::node_presentation(node, None)).await
    else {
        return false;
    };
    while reference.node() == Some(node) {
        let _ = next_frame().await;
        match run_on_main_thread(move || {
            nsh_platform_windows::node_presentation(node, Some(baseline))
        })
        .await
        {
            Ok(Some((_, true))) => return true,
            Ok(Some((_, false))) => {}
            _ => return false,
        }
    }
    false
}
// Toolbar and command-palette entries share the same per-view drafts and
// confirmation methods. Neither surface owns a second editable document.
struct RichControlSet {
    blocks: Rc<crate::block_controls::BlockControls>,
    resources: Rc<crate::rich_controls::ResourceControls>,
    code: Rc<crate::code_controls::CodeControls>,
    table: Rc<crate::table_controls::TableControls>,
    slash_insert: Rc<rich_slash_insert::Insertion>,
    equation_composing: Signal<bool>,
}

#[derive(Clone, Copy)]
enum FormatAction {
    Command(&'static str),
    Paragraph,
    Link,
    Image,
    Table,
    CodeLanguage,
    ExitCode,
    Indent(bool),
}

const COPY_MARKDOWN: &str = "texzi.markdown.copyMarkdown";

const FORMAT_ACTIONS: &[(&str, FormatAction)] = &[
    ("粗体", FormatAction::Command("texzi.markdown.bold")),
    ("斜体", FormatAction::Command("texzi.markdown.italic")),
    (
        "删除线",
        FormatAction::Command("texzi.markdown.strikethrough"),
    ),
    (
        "行内代码",
        FormatAction::Command("texzi.markdown.inlineCode"),
    ),
    ("段落样式", FormatAction::Paragraph),
    ("插入或编辑链接", FormatAction::Link),
    ("图片属性", FormatAction::Image),
    ("表格操作", FormatAction::Table),
    ("代码语言", FormatAction::CodeLanguage),
    ("退出代码块", FormatAction::ExitCode),
    ("缩进", FormatAction::Indent(false)),
    ("反缩进", FormatAction::Indent(true)),
    (
        "整理本文中英文空格",
        FormatAction::Command("texzi.markdown.spaceCjk"),
    ),
    (
        "上移 Markdown 块",
        FormatAction::Command("texzi.markdown.moveBlockUp"),
    ),
    (
        "下移 Markdown 块",
        FormatAction::Command("texzi.markdown.moveBlockDown"),
    ),
    (
        "复制为 Markdown（未选文字时复制整篇）",
        FormatAction::Command(COPY_MARKDOWN),
    ),
];
impl RichControlSet {
    fn new(gate: &Rc<ModeGate>, source: &Rc<NativeView>) -> Self {
        Self {
            blocks: crate::block_controls::BlockControls::new(gate.clone(), source.clone()),
            resources: crate::rich_controls::ResourceControls::new(gate.clone(), source.clone()),
            code: crate::code_controls::CodeControls::new(gate.clone(), source.clone()),
            table: crate::table_controls::TableControls::new(gate.clone(), source.clone()),
            slash_insert: Rc::new(rich_slash_insert::Insertion::new()),
            equation_composing: signal(false),
        }
    }
    fn open(&self) -> bool {
        self.blocks.open.get()
            || self.resources.open.get()
            || self.code.open.get()
            || self.table.is_open()
            || self.slash_insert.open()
    }
    fn cancel(&self) {
        self.blocks.cancel();
        self.resources.cancel();
        self.code.cancel();
        self.table.cancel();
        self.slash_insert.cancel();
    }
    fn begin(&self, request: crate::rich_commands::FormRequest) -> Result<(), String> {
        self.cancel();
        match request {
            crate::rich_commands::FormRequest::Link => self
                .resources
                .begin(crate::rich_projection::ResourceKind::Link),
            crate::rich_commands::FormRequest::CodeLanguage => self.code.begin(),
            crate::rich_commands::FormRequest::TableAlignment
            | crate::rich_commands::FormRequest::Table => self.table.begin(),
        }
    }
}
#[cfg(test)]
#[path = "save_overlap_tests.rs"]
mod save_overlap_tests;
#[cfg(test)]
#[path = "shell_markdown_tests.rs"]
mod shell_markdown_tests;
#[cfg(test)]
#[path = "shell_task_tests.rs"]
mod shell_task_tests;
#[cfg(test)]
#[path = "shortcut_regression_tests.rs"]
mod shortcut_regression_tests;

// Keep application shortcuts in the engine keymap as well as the native menu.
// A consumed command stops the Windows menu-shortcut fallback, so this does
// not dispatch a second Open request.
fn bind_shell_shortcuts(run: Rc<dyn Fn(&str)>) {
    for &(key, id) in SHELL_SHORTCUTS {
        let run = run.clone();
        on_key_with(
            key,
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                // The workspace owns find history, including after its panel closes.
                over_focused: matches!(
                    id,
                    "texzi.find.next"
                        | "texzi.find.previous"
                        | "texzi.navigation.spotlight"
                        | "texzi.settings.open"
                        | "texzi.view.openPagedPreview"
                        | "texzi.folder.open"
                        | "texzi.sidebar.toggle"
                        | "texzi.group.splitDown"
                ),
                ..Default::default()
            },
            move |_| run(id),
        );
    }
}

// Command rows and other transient views may dispose their own owner before
// their listener returns. A modal's creation and completion belong to Shell,
// so the dialog answer must not inherit that listener's cancellation scope.
fn await_shell_modal<F: std::future::Future + 'static>(
    owner: &Owner,
    modal: Rc<Cell<bool>>,
    show: impl FnOnce() -> F,
    done: impl FnOnce(F::Output) + 'static,
) {
    owner.run(|| {
        modal.set(true);
        let answer = show();
        spawn(async move {
            let result = answer.await;
            modal.set(false);
            done(result);
        });
    });
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Rc::ptr_eq(&self.source, &other.source)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    Closed,
    Inactive,
    Active,
}

#[derive(Clone, PartialEq)]
struct WorkspaceIssue {
    path: PathBuf,
    reason: &'static str,
    recovered: bool,
}

struct Shell {
    owner: Owner,
    window: WindowRef,
    docs: Signal<Vec<Rc<Document>>>,
    active: Signal<u64>,
    settings: Rc<settings::Settings>,
    settings_view: Rc<settings_view::SettingsView>,
    settings_tab: Signal<SettingsTab>,
    session: RefCell<Option<Rc<session_recovery::Session>>>,
    recovery_split: RefCell<Option<(u64, session_recovery::Split)>>,
    next: Cell<u64>,
    closed: RefCell<Vec<ClosedTab>>,
    imports: large_file::ImportQueue,
    root: Signal<Option<PathBuf>>,
    failed_root: Signal<Option<WorkspaceIssue>>,
    sidebar: Signal<bool>,
    toolbox_open: Signal<bool>,
    sidebar_width: Signal<f32>,
    compact_drawer: Signal<bool>,
    sidebar_drag_start: Signal<f32>,
    notice: Signal<String>,
    panel: Signal<String>,
    line_endings_target: Cell<Option<(u64, bool)>>,
    line_endings_cancel: ElementRef,
    goto_line: goto_line::State,
    language_picker: language_picker::State,
    text_transform: text_transform_panel::State,
    palette_query: Signal<String>,
    quick_scope: Signal<QuickScope>,
    quick_generation: Cell<u64>,
    quick_focus_origin: Cell<Option<(u64, bool)>>,
    quick_command: ComponentRef<nsh_base::Command>,
    quick_composing: Signal<bool>,
    open_title_menu: Signal<Option<title_menu::Selection>>,
    title_menu_target: Signal<Option<nsh_platform_windows::TextMenuTarget>>,
    title_menu_generation: Cell<u64>,
    find_panel: find_panel::State,
    zen: Signal<bool>,
    zen_window: fullscreen_zen::WindowSession,
    zen_exit: Rc<crate::zen_state::ZenState>,
    source_ref: Cell<Option<ComponentRef<Editor>>>,
    modal: Rc<Cell<bool>>,
    draft_dialog_host: ElementRef,
    draft_close_focus_epoch: Cell<u64>,
    auto_saving: Signal<Option<u64>>,
    saving_explicitly: Signal<bool>,
    last_save_receipt: Signal<Option<save_status::SaveReceipt>>,
    split: Signal<Option<Rc<Document>>>,
    split_down: Signal<bool>,
    split_share: Signal<f32>,
    second_active: Signal<bool>,
    expanded: Signal<Vec<PathBuf>>,
    hits: Signal<Vec<SearchHit>>,
    search_query: Signal<String>,
    search_origin: Signal<Option<(PathBuf, String, SearchFlags)>>,
    search_flags: Signal<SearchFlags>,
    search_generation: Cell<u64>,
    search_composing: Signal<bool>,
    sidebar_selected: Signal<Option<(PathBuf, Range<usize>)>>,
    search_notice: Signal<SearchStatus>,
    folder_match: Signal<Option<OpenedFolderMatch>>,
    searching: Signal<bool>,
    search_cancel: RefCell<Option<Arc<AtomicBool>>>,
    recent: Signal<Vec<PathBuf>>,
    quick_files: Signal<Vec<crate::quick_open::Candidate>>,
    quick_origin: Signal<Option<PathBuf>>,
    quick_notice: Signal<SearchStatus>,
    quick_scanning: Signal<bool>,
    quick_cancel: RefCell<Option<Arc<AtomicBool>>>,
}
enum ClosedTab {
    Document(Rc<Document>),
    File(PathBuf),
}
pub(crate) fn foreground() -> Hsla {
    if dark() {
        rgb(0xe5e9f0).into()
    } else {
        rgb(0x20242b).into()
    }
}
pub(crate) fn background() -> Hsla {
    if dark() {
        rgb(0x191d23).into()
    } else {
        white()
    }
}
fn frame() -> Hsla {
    current_color("paper-subtle")
}

fn secondary_foreground() -> Hsla {
    current_color("muted-readable")
}

fn divider() -> Hsla {
    current_color("chrome-edge")
}

fn indicator() -> Hsla {
    current_color("iris")
}

fn selected_surface() -> Hsla {
    current_color("selected-bg")
}

impl Shell {
    fn primary(&self) -> Option<Rc<Document>> {
        self.docs
            .with(|ds| ds.iter().find(|d| d.id == self.active.get()).cloned())
    }
    fn current(&self) -> Option<Rc<Document>> {
        if self.settings_active() {
            return None;
        }
        self.selected_document()
    }

    fn selected_document(&self) -> Option<Rc<Document>> {
        if self.second_active.get() {
            self.split.get().or_else(|| self.primary())
        } else {
            self.primary()
        }
    }

    fn mode_glass_allowed(&self) -> bool {
        let panel = self.panel.get();
        !is_quick_panel(&panel)
            && !find_panel::is_open(&panel)
            && self.open_title_menu.with(Option::is_none)
            && !self
                .current()
                .is_some_and(|doc| doc.displayed_rich() && doc.controls.table.is_open())
    }

    fn settings_active(&self) -> bool {
        self.settings_tab.get() == SettingsTab::Active
    }

    fn show_settings(self: &Rc<Self>) {
        self.open_settings(false);
    }

    fn open_settings(self: &Rc<Self>, reveal_target: bool) {
        if self.modal.get() || self.current().is_some_and(|doc| doc.gate.busy()) {
            return;
        }
        self.zen_exit.reset();
        self.cancel_quick(false);
        self.panel.set(String::new());
        self.leave_editor_document(None);
        self.goto_line.advance_focus();
        self.settings_tab.set(SettingsTab::Active);
        if reveal_target {
            let focus_epoch = self.goto_line.focus_epoch();
            let shell = Rc::downgrade(self);
            self.owner.run(|| {
                spawn(async move {
                    let _ = next_frame().await;
                    if let Some(shell) = shell.upgrade()
                        && shell.settings_active()
                        && shell.goto_line.focus_epoch() == focus_epoch
                    {
                        shell.settings_view.focus_target();
                    }
                });
            });
        } else {
            self.restore_editor_focus();
        }
    }

    fn dismiss_settings(self: &Rc<Self>, close: bool) {
        let active = self.settings_active();
        if active {
            self.settings_view
                .commit_font_size(&self.settings, self.root);
        }
        if close {
            self.settings_view.discard_font_size_draft();
        }
        self.settings_tab.set(if close {
            SettingsTab::Closed
        } else {
            SettingsTab::Inactive
        });
        if active {
            self.restore_editor_focus();
        }
    }

    fn show_documents(&self) {
        if self.settings_active() {
            // Changing tabs can leave the numeric input without delivering Blur.
            self.settings_view
                .commit_font_size(&self.settings, self.root);
            self.settings_tab.set(SettingsTab::Inactive);
        }
    }

    fn activate_primary(&self, id: u64) {
        self.compact_drawer.set(false);
        self.leave_editor_document(Some(id));
        if let Some(previous) = self.primary().filter(|previous| previous.id != id) {
            session_recovery::keep_scroll(&previous);
        }
        self.active.set(id);
        self.second_active.set(false);
        self.show_documents();
    }

    fn leave_editor_document(&self, next: Option<u64>) {
        if let Some(previous) = self.current().filter(|doc| Some(doc.id) != next) {
            previous.auto_save.leave_document();
        }
    }

    fn body_blurred(&self, doc: &Document, second: bool, rich: bool) {
        if doc.editing_focus.get_untracked() == Some(rich) {
            doc.editing_focus.set(None);
        }
        let same_document_switch = self.current().is_some_and(|current| {
            current.id == doc.id
                && (self.second_active.get() != second
                    || current.displayed_rich() != rich
                    || current.pending_mode.get().is_some()
                    || (rich && current.gate.equation_editor().is_some()))
        });
        doc.auto_save
            .blur_editor(second, rich, same_document_switch);
    }

    fn body_focused(&self, doc: &Rc<Document>, second: bool, rich: bool) {
        self.goto_line.advance_focus();
        let shown = if second {
            self.split.get()
        } else {
            self.primary()
        };
        if !self.settings_active()
            && shown.is_some_and(|shown| Rc::ptr_eq(&shown, doc))
            && doc.displayed_rich() == rich
        {
            self.leave_editor_document(Some(doc.id));
            self.second_active.set(second);
            doc.editing_focus.set(Some(rich));
            doc.auto_save.focus_editor(second, rich);
        }
    }

    fn leave_second_group(&self) {
        self.leave_editor_document(self.primary().map(|doc| doc.id));
        self.split.set(None);
        self.recovery_split.borrow_mut().take();
        self.second_active.set(false);
    }

    fn step_document_tab(self: &Rc<Self>, forward: bool) {
        if self.settings_active() {
            let target = self
                .docs
                .with(|docs| (if forward { docs.first() } else { docs.last() }).map(|doc| doc.id));
            if let Some(target) = target {
                self.activate_primary(target);
            }
        } else if self.second_active.get() {
            self.notice
                .set("当前编辑组只有一个标签，已保持当前组".into());
        } else {
            let target = self.docs.with(|docs| {
                let at = docs.iter().position(|doc| doc.id == self.active.get())?;
                let next = if forward { at + 1 } else { at + docs.len() - 1 };
                Some(docs[next % docs.len()].id)
            });
            if let Some(target) = target {
                self.activate_primary(target);
            }
        }
        self.restore_editor_focus();
    }

    fn preference(&self, id: &str) -> serde_json::Value {
        self.settings.effective(id, self.root.get().as_deref()).0
    }

    fn source_wrap(&self, doc: &Document) -> bool {
        !doc.source_wrap_limited() && self.source_wrap_preference(doc)
    }

    fn source_wrap_preference(&self, doc: &Document) -> bool {
        doc.wrap.get().unwrap_or_else(|| {
            let id = if doc.is_markdown() {
                settings::WRAP_MARKDOWN
            } else if doc.source_language().is_some()
                || doc.language_mode.get() == source_highlight::LanguageMode::Automatic
                    && doc.path.with(|path| {
                        path.as_deref().is_some_and(|path| {
                            nsh_base::editor::known_language(&path.to_string_lossy()).is_some()
                        })
                    })
            {
                settings::WRAP_CODE
            } else {
                settings::WRAP_TEXT
            };
            self.preference(id) == "on"
        })
    }

    fn source_font_size(&self) -> f32 {
        self.preference(settings::FONT_SIZE).as_u64().unwrap() as f32
    }

    fn rich_body_font_size(&self) -> f32 {
        let (size, scope) = self
            .settings
            .effective(settings::FONT_SIZE, self.root.get().as_deref());
        if scope == "默认" {
            font_size("richBody")
        } else {
            size.as_u64().unwrap() as f32
        }
    }

    fn source_font_family(&self) -> String {
        let family = self.preference(settings::FONT_FAMILY);
        settings::source_font_stack(family.as_str().unwrap())
    }

    fn zen_reading_width(&self, rich: bool) -> Points {
        let (family, size) = if rich {
            ("system-ui".to_owned(), self.rich_body_font_size())
        } else {
            (self.source_font_family(), self.source_font_size())
        };
        let family = nsh_core::css_font_families(&family);
        let size = size * nsh_core::element::font_scale();
        nsh_core::element::measure_text(&format!("{size}px {family}"), &"0".repeat(68))
            .min(px(620.0))
    }

    fn tab_size(&self, doc: &Document) -> u32 {
        doc.tab_size
            .get()
            .unwrap_or_else(|| self.preference(settings::TAB_SIZE).as_u64().unwrap() as u32)
    }

    fn set_theme(&self, theme: &str) {
        if !self
            .settings
            .apply(settings::THEME, None, Some(theme.into()))
        {
            self.notice
                .set(self.settings.error.get().unwrap_or_default());
        }
    }

    fn new() -> Rc<Self> {
        let s = Rc::new(Self {
            owner: Owner::current(),
            window: current_window(),
            docs: signal(vec![]),
            active: signal(0),
            settings: Rc::new(settings::Settings::new()),
            settings_view: Rc::new(settings_view::SettingsView::new()),
            settings_tab: signal(SettingsTab::Closed),
            session: RefCell::new(None),
            recovery_split: RefCell::new(None),
            next: Cell::new(1),
            closed: RefCell::new(vec![]),
            imports: Default::default(),
            root: signal(None),
            failed_root: signal(None),
            sidebar: signal(true),
            toolbox_open: signal(false),
            sidebar_width: signal(metric("sidebar")),
            compact_drawer: signal(false),
            sidebar_drag_start: signal(232.0),
            notice: signal(String::new()),
            panel: signal(String::new()),
            line_endings_target: Cell::new(None),
            line_endings_cancel: element_ref(),
            goto_line: goto_line::State::new(),
            language_picker: language_picker::State::new(),
            text_transform: text_transform_panel::State::new(),
            palette_query: signal(String::new()),
            quick_scope: signal(QuickScope::All),
            quick_generation: Cell::new(0),
            quick_focus_origin: Cell::new(None),
            quick_command: component_ref(),
            quick_composing: signal(false),
            open_title_menu: signal(None),
            title_menu_target: signal(None),
            title_menu_generation: Cell::new(0),
            find_panel: find_panel::State::new(),
            zen: signal(false),
            zen_window: fullscreen_zen::WindowSession::new(),
            zen_exit: crate::zen_state::ZenState::new(),
            source_ref: Cell::new(None),
            modal: Rc::new(Cell::new(false)),
            draft_dialog_host: element_ref(),
            draft_close_focus_epoch: Cell::new(0),
            auto_saving: signal(None),
            saving_explicitly: signal(false),
            last_save_receipt: signal(None),
            split: signal(None),
            split_down: signal(false),
            split_share: signal(splitter::EQUAL_SHARE),
            second_active: signal(false),
            expanded: signal(vec![]),
            hits: signal(vec![]),
            search_query: signal(String::new()),
            search_origin: signal(None),
            search_flags: signal(SearchFlags::default()),
            search_generation: Cell::new(0),
            search_composing: signal(false),
            sidebar_selected: signal(None),
            search_notice: signal(SearchStatus::default()),
            folder_match: signal(None),
            searching: signal(false),
            search_cancel: RefCell::new(None),
            recent: signal(vec![]),
            quick_files: signal(vec![]),
            quick_origin: signal(None),
            quick_notice: signal(SearchStatus::default()),
            quick_scanning: signal(false),
            quick_cancel: RefCell::new(None),
        });
        s.track_zen_window_placement();
        let preferences = s.clone();
        let window_focused = computed(move || {
            preferences
                .window
                .state()
                .is_some_and(|state| state.focused)
        });
        let preferences = s.settings.clone();
        effect(move || {
            if window_focused.get() {
                untracked(|| preferences.refresh());
            }
        });
        settings::Settings::watch(&s.settings, s.owner);
        let preferences = s.settings.clone();
        let theme =
            computed(
                move || match preferences.effective(settings::THEME, None).0.as_str() {
                    Some("light") => Appearance::Light,
                    Some("dark") => Appearance::Dark,
                    _ => Appearance::System,
                },
            );
        effect(move || set_color_scheme(theme.get()));
        auto_save::install(&s);
        s.watch_draft_close_focus();
        let split = s.split.clone();
        let notice = s.notice.clone();
        effect(move || {
            if split.with(Option::is_none)
                && untracked(|| notice.with(|message| message == SAME_DOCUMENT_SPLIT_NOTICE))
            {
                notice.set(String::new());
            }
        });
        find_panel::install(&s);
        goto_line::install(&s);
        language_picker::install(&s);
        text_transform_panel::install(&s);
        let mode_shell = Rc::downgrade(&s);
        effect(move || {
            let Some(shell) = mode_shell.upgrade() else {
                return;
            };
            if shell.markdown_body_accepts_mode_key() {
                on_key_with(
                    "mod+e",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        for_focus: true,
                        over_focused: true,
                        repeat: false,
                        ..Default::default()
                    },
                    move |_| {
                        if shell.markdown_body_accepts_mode_key() {
                            shell.run("texzi.markdown.toggleSource");
                        }
                    },
                );
            }
        });
        let title_shell = Rc::downgrade(&s);
        effect(move || {
            if let Some(shell) = title_shell.upgrade() {
                let mut attributes = WindowAttributes::default();
                attributes.title = Some(save_status::window_title(&shell).into());
                shell.window.set(attributes);
            }
        });
        sidebar_search::install(&s);
        let workspace = s.clone();
        let previous_group = stored(None::<(Rc<Document>, bool)>);
        effect(move || {
            let current = if workspace.settings_active() {
                None
            } else {
                workspace
                    .current()
                    .map(|doc| (doc, workspace.second_active.get()))
            };
            if let Some((previous, second)) = previous_group.replace(current.clone())
                && !current
                    .as_ref()
                    .is_some_and(|(doc, group)| *group == second && Rc::ptr_eq(&previous, doc))
            {
                previous.gate.invalidate_implicit_table_roundtrip();
            }
        });
        // Notify observers must precede actual Shell bindings: NSH chooses
        // one newest match, so later registration could shadow a real command.
        let reset = s.zen_exit.clone();
        crate::zen_state::bind_reset_on_other_keys(reset.armed, Rc::new(move || reset.reset()));
        let shell = s.clone();
        effect(move || {
            if !shell.window.state().is_some_and(|state| state.focused)
                || shell.zen.get() && shell.current().is_some_and(|doc| doc.gate.busy())
            {
                untracked(|| shell.zen_exit.reset());
            }
        });
        let quick = s.clone();
        effect(move || {
            let root = quick.root.get();
            let panel = quick.panel.get();
            if quick_lists_files(&panel) {
                quick.start_quick(root);
            } else {
                quick.cancel_quick(false);
            }
            if !is_quick_panel(&panel) {
                quick.quick_composing.set(false);
            }
        });
        s.add_blank();
        let mut attributes = WindowAttributes::default();
        attributes.close_on_press = Some(false);
        s.window.set(attributes);

        let close = s.clone();
        s.window.on_close_press(move |_| close.close_window());
        let menus = s.clone();
        effect(move || {
            let _ = menus.active.get();
            let _ = menus.docs.get();
            let run = menus.clone();
            crate::native_menu::install(
                Rc::new(move |id| run.run(id)),
                |id| menus.blocked(id),
                menus.zen.get(),
            );
        });
        let shortcuts = s.clone();
        bind_shell_shortcuts(Rc::new(move |id| {
            if id != "texzi.navigation.spotlight" || shortcuts.open_title_menu.with(Option::is_none)
            {
                shortcuts.run(id);
            }
        }));
        let menus = s.clone();
        on_key(crate::native_menu::MENU_KEY, move |_| {
            menus.show_title_menu(None)
        });
        for group in MenuGroup::ALL {
            let menus = s.clone();
            on_key_with(
                group.shortcut(),
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| menus.show_title_menu(Some(group)),
            );
        }
        title_menu::bind_group_navigation(s.clone());
        for index in 1..=8u8 {
            let s = s.clone();
            on_key(&format!("mod+{index}"), move |_| {
                if !s.modal.get() && !s.current().is_some_and(|d| d.gate.busy()) {
                    s.focus_group(index);
                }
            });
        }
        let escape = s.clone();
        on_key("escape", move |_| escape.handle_escape());
        let source_escape = {
            let escape = s.clone();
            computed(move || escape.zen_source_escape())
        };
        let escape = s.clone();
        effect(move || {
            if !source_escape.get() || escape.escape_blocked() {
                return;
            }
            let escape = escape.clone();
            // Windows treats Escape as a text key. Let Zen observe it before
            // the focused input's native Escape handling can blur the field.
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    pass_through: true,
                    ..Default::default()
                },
                move |_| {
                    if source_escape.get() {
                        escape.handle_escape();
                    }
                },
            );
        });
        s
    }
    fn add_blank(&self) {
        let encoding = self.preference(settings::DEFAULT_ENCODING);
        let eol = self.preference(settings::DEFAULT_EOL);
        let (format, eol) =
            settings::new_document_format(encoding.as_str().unwrap(), eol.as_str().unwrap());
        self.add(self.owner.run(|| NativeView::new_file(format, eol)), None);
    }
    fn content_width(&self) -> f32 {
        self.window
            .state()
            .map_or(880.0, |state| state.content_bounds.size.width.0)
    }

    fn title_room(&self) -> f32 {
        self.content_width() - self.window.title_bar().right.0
    }

    fn quick_panel_width(&self) -> Points {
        px(metric("spotWidth").min((self.content_width() - 28.0).max(0.0)))
    }

    fn compact_menu(&self) -> bool {
        self.content_width() < metric("compactBelow")
            || self.title_room()
                < TITLE_ICON_WIDTH
                    + TITLE_MENU_WIDTH * MenuGroup::ALL.len() as f32
                    + TITLE_SEARCH_GAP
                    + 64.0
    }

    fn title_menu_end(&self) -> f32 {
        let count = if self.compact_menu() {
            1
        } else {
            MenuGroup::ALL.len()
        };
        TITLE_ICON_WIDTH + TITLE_MENU_WIDTH * count as f32
    }

    fn title_search_width(&self) -> Points {
        let room = self.title_room() - self.title_menu_end() - TITLE_SEARCH_GAP - TITLE_DRAG_MIN;
        let desired = if self.compact_menu() {
            metric("field")
        } else {
            360.0
        };
        px(room.clamp(0.0, desired))
    }

    fn title_search_left(&self) -> f32 {
        let after_menu = self.title_menu_end() + TITLE_SEARCH_GAP;
        if self.compact_menu() {
            return after_menu;
        }
        let search = self.title_search_width().0;
        let centered = self.content_width() * 0.55 - search / 2.0;
        centered
            .min(self.title_room() - search - TITLE_DRAG_MIN)
            .max(after_menu)
    }

    fn drawer(&self) -> Signal<bool> {
        if self.compact_menu() {
            self.compact_drawer
        } else {
            self.sidebar
        }
    }

    fn toggle_files(self: &Rc<Self>) {
        if self.toolbox_open.get_untracked() {
            self.toolbox_open.set(false);
            self.drawer().set(true);
            return;
        }
        if self.panel.get() == "folder" {
            self.close_panel();
            self.drawer().set(true);
        } else if self.settings_active() {
            self.dismiss_settings(false);
            self.drawer().set(true);
        } else {
            self.run("texzi.sidebar.toggle");
        }
    }

    fn toolbox_visible(&self) -> bool {
        self.toolbox_open.get() && !self.zen.get() && !self.settings_active()
    }

    fn show_title_menu(self: &Rc<Self>, group: Option<MenuGroup>) {
        if self.modal.get() || self.current().is_some_and(|doc| doc.gate.busy()) {
            return;
        }
        if !self.zen.get() {
            title_menu::open(
                self,
                group.map_or(title_menu::Selection::Root, title_menu::Selection::Group),
            );
            return;
        }
        let run = self.clone();
        let run: Rc<dyn Fn(&str)> = Rc::new(move |id| run.run(id));
        let blocked = |id: &str| self.blocked(id);
        let mut entries = match group {
            Some(group) => crate::native_menu::entries(group, &run, &blocked, self.zen.get()),
            None => crate::native_menu::groups(&run, &blocked, self.zen.get()),
        };
        if group.is_none() && self.compact_menu() {
            use nsh_core::element::desktop::MenuItem;

            let settings = self.clone();
            let files = self.clone();
            let search = self.clone();
            entries.push(MenuItem::separator());
            entries.push(MenuItem::new("资源管理器").on_select(move || files.toggle_files()));
            if blocked("texzi.find.inFolder").is_none() {
                entries.push(
                    MenuItem::new("文件夹搜索")
                        .on_select(move || search.run("texzi.find.inFolder")),
                );
            }
            entries.push(MenuItem::new("设置").on_select(move || settings.show_settings()));
        }
        let at = point(
            px(TITLE_ICON_WIDTH
                + TITLE_MENU_WIDTH
                    * if self.compact_menu() {
                        0.0
                    } else {
                        group.map_or(0.0, MenuGroup::position)
                    }),
            px(metric("title")),
        );
        self.owner.run(|| {
            let _ = popup_menu_at(entries, at);
        });
    }
    fn add(&self, source: Rc<NativeView>, path: Option<PathBuf>) {
        self.add_with_mode(source, path, None);
    }
    fn add_with_mode(
        &self,
        source: Rc<NativeView>,
        path: Option<PathBuf>,
        restored_mode: Option<bool>,
    ) -> Rc<Document> {
        let doc = self.unlisted_document(source, path, restored_mode);
        self.show_new(doc.clone());
        doc
    }
    fn unlisted_document(
        &self,
        source: Rc<NativeView>,
        path: Option<PathBuf>,
        restored_mode: Option<bool>,
    ) -> Rc<Document> {
        let id = self.next.get();
        self.next.set(id + 1);
        let start_rich =
            self.initial_markdown_rich(path.as_deref(), source.disk_len(), restored_mode);
        self.make_document(id, source, path, None, start_rich)
    }
    fn initial_markdown_rich(
        &self,
        path: Option<&Path>,
        bytes: u64,
        restored: Option<bool>,
    ) -> bool {
        path.is_some_and(is_markdown)
            && bytes <= large_file::SOURCE_ONLY_BYTES
            && restored.unwrap_or_else(|| self.preference(settings::MARKDOWN_VIEW) == "wysiwyg")
    }
    fn make_document(
        &self,
        id: u64,
        source: Rc<NativeView>,
        path: Option<PathBuf>,
        large: Option<Rc<LargeFile>>,
        start_rich: bool,
    ) -> Rc<Document> {
        let path = self.owner.run(|| signal(path));
        let rich = self.owner.run(|| source.sibling().expect("rich view"));
        let gate = self
            .owner
            .run(|| ModeGate::new_with_document_path(source.clone(), rich, path));
        if start_rich {
            self.owner.run(|| gate.to_rich());
        }
        let reference = self.owner.run(component_ref::<Editor>);
        let rich_reference = self
            .owner
            .run(component_ref::<nsh_base::rich_editor::view::RichEditor>);
        let controls = self.owner.run(|| RichControlSet::new(&gate, &source));
        let wrap = self.owner.run(|| signal(None));
        Rc::new(Document {
            id,
            path,
            language_mode: self
                .owner
                .run(|| signal(source_highlight::LanguageMode::Automatic)),
            source,
            gate,
            large,
            reference,
            source_editor_laid_out: self.owner.run(|| signal(false)),
            editing_focus: self.owner.run(|| signal(None)),
            rich_reference,
            controls,
            frontmatter: self.owner.run(frontmatter_card::State::new),
            wrap,
            tab_size: self.owner.run(|| signal(None)),
            retained_scroll: self.owner.run(|| signal(None)),
            auto_save: self.owner.run(|| Rc::new(auto_save::State::new())),
            pending_mode: self.owner.run(|| signal(None)),
            import_complete: Cell::new(false),
            body: self.owner.run(element_ref),
        })
    }
    fn show_new(&self, doc: Rc<Document>) {
        let id = doc.id;
        self.docs.update(|ds| ds.push(doc));
        self.activate_primary(id);
        if self.panel.get_untracked() != "folder" {
            self.panel.set(String::new());
        }
        self.notice.set(String::new());
    }
    fn settings_blocks_command(&self, id: &str) -> bool {
        self.settings_active()
            && document_action(id)
            && !(id == crate::native_menu::ZEN_COMMAND
                && (self.zen.get() || self.zen_window.changing.get()))
    }

    fn blocked(&self, id: &str) -> Option<String> {
        if id == text_transform_panel::COMMAND {
            return text_transform_panel::command_block_reason(self);
        }
        if id == "texzi.view.openPagedPreview" && !large_file::current_page_available(self) {
            return Some(NO_PAGED_PREVIEW.into());
        }
        if matches!(id, "texzi.view.toggleFullScreen" | "texzi.view.exitZen")
            && self.zen_window.changing.get()
        {
            return Some("正在切换全屏 Zen。".into());
        }
        if id == "texzi.view.toggleFullScreen" && self.zen.get() {
            return Some("请先退出全屏 Zen。".into());
        }
        if self.settings_blocks_command(id) {
            return Some("请先切回文档".into());
        }
        if self.current().is_some_and(|doc| !doc.editable_body_ready())
            && large_file::requires_editable(id)
        {
            return Some("此标签尚未载入完整编辑模型，分页内容仅供查看和复制。".into());
        }
        if id == line_endings::COMMAND {
            let doc = match self.current() {
                Some(doc) => doc,
                None => return Some("没有活动文档".into()),
            };
            if [self.primary(), self.split.get()]
                .into_iter()
                .flatten()
                .any(|view| view.id == doc.id && view.gate.busy())
            {
                return Some("请先完成或取消中文组合".into());
            }
        }
        if find_panel::Toggle::command(id).is_some() && !find_panel::is_open(&self.panel.get()) {
            return Some("请先打开文内查找".into());
        }
        if id == "texzi.editor.toggleWrap"
            && self.current().is_some_and(|doc| doc.source_wrap_limited())
        {
            return Some("大文档已暂时关闭自动换行，设置保持原值。".into());
        }
        if matches!(id, "texzi.markdown.toggleSource" | COPY_MARKDOWN)
            && !self.current().is_some_and(|doc| doc.is_markdown())
        {
            return Some("当前文档未采用 Markdown 语言模式。".into());
        }
        if self.current().is_some_and(|d| d.gate.busy()) {
            return Some("请先完成或取消中文组合".into());
        }
        if id == crate::rich_links::OPEN_COMMAND {
            return self.current().map_or_else(
                || Some("没有活动文档".into()),
                |doc| doc.gate.current_link_block_reason(),
            );
        }
        if matches!(id, "texzi.group.splitRight" | "texzi.group.splitDown")
            && self.split.get().is_some()
        {
            return Some(
                "当前实现只有两个编辑组，继续新建组尚未完成；本次未新增组，也不改变原分屏方向。"
                    .into(),
            );
        }
        if crate::rich_commands::handles(id) {
            let doc = match self.current() {
                Some(doc) => doc,
                None => return Some("没有活动文档".into()),
            };
            return crate::rich_commands::availability(&doc.gate, &doc.source, id, true).err();
        }
        (!supported(id)).then(|| "此命令尚未完成接线，当前文档保持原样。".into())
    }
    fn explain(self: &Rc<Self>, title: &str, message: &str) {
        self.notice.set(message.into());
        // A palette selection unmounts its own owner. Both the native dialog
        // request and its answer task must outlive that transient command row;
        // otherwise its cleanup cancels the task and leaves `modal` set forever.
        let s = self.clone();
        await_shell_modal(
            &self.owner,
            self.modal.clone(),
            || {
                if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1"))
                {
                    log::info!("TX_SHELL_MODAL action=open");
                }
                nsh_base::alert_dialog()
                    .title(title.to_owned())
                    .description(message.to_owned())
                    .action("ok", "知道了")
                    .close_on_escape(true)
                    .show()
            },
            move |result| {
                if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1"))
                {
                    log::info!(
                        "TX_SHELL_MODAL action=answer ok={} modal=false",
                        result.is_ok()
                    );
                }
                s.restore_editor_focus();
            },
        );
    }
    fn zen_stamp(&self) -> Option<crate::zen_state::Stamp> {
        let doc = self.current()?;
        let snapshot = doc.source.snapshot().ok()?;
        let rich_mode = doc.gate.rich_mode.get();
        Some(crate::zen_state::Stamp {
            document: doc.id,
            group: if self.second_active.get() { 2 } else { 1 },
            rich_mode,
            revision: snapshot.revision,
            view_epoch: snapshot.view_epoch,
            rich_state_revision: rich_mode.then(|| doc.gate.session().state().revision()),
        })
    }
    fn remember(&self, path: &Path) {
        self.recent.update(|paths| {
            paths.retain(|old| !old.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
            paths.insert(0, path.to_path_buf());
            paths.truncate(50);
        });
    }
    fn cancel_quick(&self, explain: bool) {
        if let Some(cancel) = self.quick_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.quick_scanning.set(false);
        if explain {
            self.quick_notice
                .set("已取消目录扫描；已打开和最近文件仍可选择".into());
        }
    }
    fn start_quick(self: &Rc<Self>, root: Option<PathBuf>) {
        self.cancel_quick(false);
        self.quick_files.set(vec![]);
        self.quick_origin.set(root.clone());
        let Some(root) = root else {
            self.quick_notice
                .set("未打开文件夹；可搜索已打开和本次会话最近文件".into());
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        *self.quick_cancel.borrow_mut() = Some(cancel.clone());
        self.quick_scanning.set(true);
        self.quick_notice
            .set("正在列出当前文件夹的文件；可以先搜索已打开和最近文件".into());
        let worker_root = root.clone();
        let worker_cancel = cancel.clone();
        let limits = crate::quick_open::ScanLimits::default();
        let work = blocking(move || crate::quick_open::scan(worker_root, limits, worker_cancel));
        let shell = self.clone();
        spawn(async move {
            let result = work.await;
            let current = shell
                .quick_cancel
                .borrow()
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &cancel));
            if !current || shell.root.get() != Some(root) || !quick_lists_files(&shell.panel.get())
            {
                return;
            }
            shell.quick_scanning.set(false);
            match result {
                Ok(report) => {
                    shell.quick_notice.set(SearchStatus::quick(&report, limits));
                    shell.quick_files.set(report.files);
                }
                Err(error) => shell
                    .quick_notice
                    .set(format!("目录候选扫描失败：{error}").into()),
            }
        });
    }
    fn open(self: &Rc<Self>, path: &Path) {
        let path = match path.canonicalize() {
            Ok(p) => p,
            Err(e) => {
                self.explain("无法打开文件", &e.to_string());
                return;
            }
        };
        if let Err(error) = self.open_canonical_file(path) {
            self.explain("读取失败", &error);
        }
    }

    fn open_canonical_file(self: &Rc<Self>, path: PathBuf) -> Result<(), String> {
        self.open_canonical_with_view(path, None).map(|_| ())
    }

    fn open_canonical_with_view(
        self: &Rc<Self>,
        path: PathBuf,
        restored_view: Option<session_recovery::EditorView>,
    ) -> Result<Rc<Document>, String> {
        if let Some(doc) = self.docs.with(|ds| {
            ds.iter()
                .find(|d| {
                    d.path
                        .get()
                        .as_ref()
                        .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                })
                .cloned()
        }) {
            self.remember(&path);
            self.activate_primary(doc.id);
            self.restore_editor_focus();
            return Ok(doc);
        }
        let file =
            texzi_document::files::paged::FileSource::open(&path).map_err(|e| e.to_string())?;
        if file.len >= LARGE_BYTES
            || restored_view.is_some()
                && session_recovery::restoring_archived_original(self, self.next.get(), &path)
        {
            return Ok(self.open_large(path, Arc::new(file), None, restored_view, None));
        }
        let prepared = match crate::editor_owner::PreparedFile::from_source(
            &file,
            LARGE_BYTES - 1,
            &AtomicBool::new(false),
            None,
        ) {
            Ok(prepared) => prepared,
            Err(crate::editor_owner::PrepareError::LineLimit(encoding)) => {
                return Ok(self.open_large(
                    path,
                    Arc::new(file),
                    Some(encoding),
                    restored_view,
                    None,
                ));
            }
            Err(crate::editor_owner::PrepareError::BytePreview(preview)) => {
                return Ok(self.open_byte_preview(path, Arc::new(file), preview));
            }
            Err(e) => return Err(e.to_string()),
        };
        let source = self.owner.run(|| prepared.attach())?;
        if let Some(view) = &restored_view {
            view.restore_source(&source);
        }
        self.remember(&path);
        let doc = self.add_with_mode(
            source,
            Some(path),
            restored_view.as_ref().map(|view| view.rich),
        );
        if let Some(view) = restored_view {
            view.restore_view(&doc);
        }
        Ok(doc)
    }
    fn open_folder(self: &Rc<Self>, path: &Path) {
        match resolve_workspace_root(path) {
            Ok(path) => self.show_folder(path),
            Err(error) => self.explain("无法打开文件夹", &error.to_string()),
        }
    }

    fn show_folder(&self, path: PathBuf) {
        self.failed_root.set(None);
        self.root.set(Some(path));
        self.sidebar.set(true);
        self.drawer().set(true);
    }

    fn load_window_workspace(&self, path: &Path, recovered: bool) {
        match resolve_workspace_root(path) {
            Ok(path) => self.show_folder(path),
            Err(error) => {
                self.failed_root.set(Some(WorkspaceIssue {
                    path: path.to_owned(),
                    reason: error.reason(),
                    recovered,
                }));
                self.sidebar.set(true);
                self.drawer().set(true);
            }
        }
    }

    fn restore_workspace(&self, path: Option<PathBuf>) {
        self.root.set(None);
        self.failed_root.set(None);
        if let Some(path) = path {
            self.load_window_workspace(&path, true);
        }
    }

    fn recovery_workspace_path(&self) -> Option<PathBuf> {
        self.root.get().or_else(|| {
            self.failed_root
                .get()
                .filter(|failure| failure.recovered)
                .map(|failure| failure.path)
        })
    }

    fn close_workspace(&self) {
        self.root.set(None);
        self.failed_root.set(None);
        self.notice.set("已关闭文件夹，已打开标签保持不变".into());
    }

    fn open_launch_request(self: &Rc<Self>, request: &StartupLaunchRequest) {
        if let Some(root) = &request.workspace {
            self.load_window_workspace(root, false);
        }
        let initial = self.current();
        let mut opened_file = false;
        let mut failures = Vec::new();
        let targets = request.files.iter().map(|path| (path, None)).chain(
            request
                .goto
                .iter()
                .map(|goto| (&goto.path, Some((goto.line, goto.column)))),
        );
        for (requested, goto) in targets {
            let result = (|| {
                let path = requested
                    .canonicalize()
                    .map_err(|error| error.to_string())?;
                let source_view =
                    goto.map(|_| session_recovery::EditorView::for_pending(false, None));
                self.open_canonical_with_view(path, source_view)
            })();
            match result {
                Ok(doc) => {
                    opened_file = true;
                    if let Some((line, column)) = goto {
                        if let Some(reader) = &doc.large {
                            reader.startup_goto.set(Some((line, column)));
                        } else if let Err(error) =
                            self.position_launched_document(doc, line, column)
                        {
                            failures.push(format!("{}：{error}", display_path(requested)));
                        }
                    }
                }
                Err(error) => failures.push(format!("{}：{error}", display_path(requested))),
            }
        }
        if opened_file && let Some(blank) = initial {
            self.docs.update(|docs| {
                docs.retain(|doc| {
                    !Rc::ptr_eq(doc, &blank)
                        || doc.path.get().is_some()
                        || doc.needs_close_confirmation()
                });
            });
        }
        if !failures.is_empty() {
            self.notice.set(format!(
                "部分启动目标未打开或定位 · {}",
                failures.join("；")
            ));
        }
    }

    fn position_launched_document(
        self: &Rc<Self>,
        doc: Rc<Document>,
        line: usize,
        column: usize,
    ) -> Result<(), String> {
        doc.gate.to_source();
        if doc.gate.rich_mode.get() {
            return Err(doc.gate.status.get());
        }
        doc.source.go_to_line_column(line, column)?;
        let second = self.second_active.get();
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if let Some(shell) = shell.upgrade()
                    && !shell.settings_active()
                    && shell.second_active.get() == second
                    && shell
                        .current()
                        .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                    && !doc.displayed_rich()
                    && let Some(api) = doc.reference.api::<EditorApi>()
                {
                    api.reveal_primary_caret(None);
                }
            })
        });
        Ok(())
    }

    fn open_dropped(self: &Rc<Self>, uris: &[String]) {
        if self.modal.get() {
            return;
        }
        if self.panel_composing() || self.current().is_some_and(|doc| doc.gate.busy()) {
            self.notice
                .set("请先完成或取消中文组合，再拖入文件。".into());
            return;
        }
        let mut folders = Vec::new();
        let mut failures = Vec::new();
        for uri in uris {
            let path = url::Url::parse(uri)
                .ok()
                .filter(|url| {
                    url.scheme() == "file"
                        && url
                            .host_str()
                            .is_none_or(|host| host.eq_ignore_ascii_case("localhost"))
                })
                .and_then(|url| url.to_file_path().ok());
            let Some(path) = path else {
                failures.push(format!("{uri}：仅支持本地文件和文件夹"));
                continue;
            };
            let result = path.canonicalize().and_then(|canonical| {
                let entry = canonical.metadata()?;
                Ok((canonical, entry))
            });
            match result {
                Ok((_, entry)) if entry.is_dir() => match resolve_workspace_root(&path) {
                    Ok(root) => folders.push(root),
                    Err(error) => failures.push(error.to_string()),
                },
                Ok((canonical, entry)) if entry.is_file() => {
                    if let Err(error) = self.open_canonical_file(canonical) {
                        failures.push(format!("{}：{error}", path.display()));
                    }
                }
                Ok(_) => failures.push(format!("{}：不是普通文件或文件夹", path.display())),
                Err(error) => failures.push(format!("{}：{error}", path.display())),
            }
        }
        match folders.len() {
            0 => {}
            1 => self.show_folder(folders.pop().unwrap()),
            _ => failures.push("一个窗口一次只能打开一个文件夹，已保留原文件树。".into()),
        }
        if !failures.is_empty() {
            self.explain("部分拖入项未打开", &failures.join("\n"));
        }
    }

    fn pick(self: &Rc<Self>, folder: bool) {
        let s = self.clone();
        await_shell_modal(
            &self.owner,
            self.modal.clone(),
            || {
                pick_paths(if folder {
                    OpenDialog::folders()
                } else {
                    OpenDialog::files().multiple(true)
                })
            },
            move |result| match result {
                Ok(Some(paths)) => {
                    for path in paths {
                        if folder {
                            s.open_folder(&path);
                        } else {
                            s.open(&path);
                        }
                    }
                }
                Ok(None) => s.notice.set("已取消打开，文档保持不变".into()),
                Err(e) => s.explain(
                    "原生打开请求失败",
                    &format!("{e}\n未读取或写入文件；原生文件请求仍待修复。"),
                ),
            },
        );
    }
    fn save(self: &Rc<Self>, all: bool, save_as: bool) {
        if self.saving_explicitly.get() {
            return;
        }
        let targets = if all {
            self.docs.with(|docs| {
                docs.iter()
                    .filter(|doc| {
                        doc.editable_body_ready() && doc.source.is_dirty().unwrap_or(true)
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            })
        } else {
            self.current()
                .into_iter()
                .filter(|doc| doc.editable_body_ready())
                .collect()
        };
        if targets.is_empty() {
            self.notice.set("没有待保存的文档".into());
            return;
        }
        if targets.iter().any(|doc| doc.gate.busy())
            || self.split.get().is_some_and(|split| {
                split.gate.busy() && targets.iter().any(|doc| doc.id == split.id)
            })
        {
            self.notice.set("请先完成或取消中文组合".into());
            return;
        }
        let shell = self.clone();
        self.saving_explicitly.set(true);
        self.owner.run(|| {
            spawn(async move {
                while shell.auto_saving.get().is_some() {
                    let _ = next_frame().await;
                }
                let result = shell.save_documents(targets, save_as).await;
                shell.saving_explicitly.set(false);
                if let Err(error) = result {
                    shell.explain("保存失败", &error);
                }
            })
        });
    }
    async fn save_dialog<F: std::future::Future>(&self, show: impl FnOnce() -> F) -> F::Output {
        while self.modal.get() {
            let _ = next_frame().await;
        }
        self.modal.set(true);
        let result = self.owner.run(show).await;
        self.modal.set(false);
        result
    }
    async fn save_documents(
        self: &Rc<Self>,
        targets: Vec<Rc<Document>>,
        save_as: bool,
    ) -> Result<(), String> {
        let mut saved = 0;
        for doc in targets {
            if doc.large.is_some() {
                return Err("只读分页或尚在加载的文件不能保存".into());
            }
            let original = doc.path.get();
            let mut choose_path = save_as || original.is_none();
            let mut use_utf8 = false;
            let mut destination = original.clone();
            let mut alias = None;
            loop {
                if choose_path {
                    let dialog = save_path_dialog(original.as_deref(), save_as);
                    destination = self.save_dialog(|| pick_save_path(dialog)).await?;
                    let Some(selected) = destination.as_deref() else {
                        self.show_cancelled_save(saved);
                        return Ok(());
                    };
                    self.restore_editor_focus();
                    // Carry the picker's proof through Retry and encoding
                    // confirmation. Only another picker response can renew it.
                    alias = match original.as_deref() {
                        Some(old) => original_save_alias(old, selected).await,
                        None => None,
                    };
                    choose_path = false;
                }
                let path = destination.as_ref().unwrap();
                let replace = original.as_deref() == Some(path.as_path());
                let pending_notice = format!("正在保存 {}", doc.name());
                self.notice.set(pending_notice.clone());
                let result = match &alias {
                    Some(proof) => {
                        doc.source
                            .save_original_alias(path.clone(), proof.clone(), use_utf8)
                            .await
                    }
                    None => doc.source.save_file(path.clone(), replace, use_utf8).await,
                };
                match result {
                    Ok(completion) => {
                        self.remember(path);
                        self.bind_saved_path(&doc, path);
                        doc.auto_save.after_explicit_save();
                        session_recovery::saved(self, &doc);
                        saved += 1;
                        if self.notice.with(|notice| *notice == pending_notice) {
                            self.notice.set(String::new());
                        }
                        self.record_save(
                            &doc,
                            path,
                            Some(completion.revision),
                            completion.newer_edits,
                        );
                        break;
                    }
                    Err(SaveError::Encoding) => {
                        if !self.save_dialog(|| self.confirm_save_as_utf8()).await? {
                            self.show_cancelled_save(saved);
                            return Ok(());
                        }
                        use_utf8 = true;
                    }
                    Err(SaveError::Other(message)) => {
                        let answer = self
                            .save_dialog(|| {
                                nsh_base::alert_dialog()
                                    .title("保存失败")
                                    .description(format!("{message}\n保存未完成，编辑内容仍在。"))
                                    .action("retry", "重试")
                                    .action("save-as", "另存为")
                                    .cancel("cancel", "取消")
                                    .close_on_escape(true)
                                    .show()
                            })
                            .await
                            .map_err(|error| error.to_string())?;
                        match answer.action.as_deref() {
                            Some("retry") => {}
                            Some("save-as") => choose_path = true,
                            _ => {
                                self.show_cancelled_save(saved);
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn bind_saved_path(self: &Rc<Self>, doc: &Rc<Document>, path: &Path) {
        doc.path.set(Some(path.to_owned()));
        if doc.is_markdown() {
            return;
        }
        let same_document = |view: &Rc<Document>| view.id == doc.id && !Rc::ptr_eq(view, doc);
        let sibling = self.split.get().filter(&same_document).or_else(|| {
            self.docs
                .with(|docs| docs.iter().find(|view| same_document(view)).cloned())
        });
        for view in std::iter::once(doc.clone()).chain(sibling) {
            if !view.displayed_rich() {
                continue;
            }
            let shell = self.clone();
            self.owner.run(|| {
                spawn(async move {
                    // A mode change started before the save may still own the view.
                    while view.pending_mode.get().is_some() && shell.contains_view(&view) {
                        let _ = next_frame().await;
                    }
                    if !view.is_markdown() && shell.contains_view(&view) {
                        shell.request_mode(view, false);
                    }
                });
            });
        }
    }

    async fn confirm_save_as_utf8(&self) -> Result<bool, String> {
        let answer = self
            .owner
            .run(|| {
                nsh_base::alert_dialog()
                    .title("当前编码无法保存部分字符")
                    .action("utf8", "改存 UTF-8")
                    .cancel("cancel", "取消")
                    .close_on_escape(true)
                    .show()
            })
            .await?;
        Ok(answer.action.as_deref() == Some("utf8"))
    }
    fn show_cancelled_save(self: &Rc<Self>, saved: usize) {
        self.restore_editor_focus();
        self.notice.set(if saved == 0 {
            "已取消保存".into()
        } else {
            format!("已保存 {saved} 个文档，已取消剩余保存")
        });
    }
    fn record_save(&self, doc: &Document, path: &Path, revision: Option<u64>, newer_edits: bool) {
        self.last_save_receipt.set(Some(save_status::SaveReceipt {
            doc_id: doc.id,
            saved_path: path.to_owned(),
            saved_revision: revision,
            newer_edits_at_completion: newer_edits,
        }));
    }
    fn close_window(self: &Rc<Self>) {
        if self.modal.get() {
            return;
        }
        if self.saving_explicitly.get() {
            self.notice.set("保存完成后可关闭窗口".into());
            return;
        }
        if self.auto_saving.get().is_some() {
            self.notice.set("自动保存完成后可关闭窗口".into());
            return;
        }
        let dirty = self.docs.with(|ds| {
            ds.iter()
                .filter(|d| d.needs_close_confirmation())
                .map(|d| d.name())
                .collect::<Vec<_>>()
        });
        if dirty.is_empty() {
            self.finish_close(false);
            return;
        }
        let s = self.clone();
        // ClosePress is an effect; another close request reruns that effect.
        // Its cleanup must not cancel the first pending confirmation.
        if session_recovery::can_keep_drafts(self) {
            let dialog = nsh_base::alert_dialog()
                .title("关闭前保留未保存内容")
                .description(format!(
                    "{}\n可以将修改保留为恢复草稿，或放弃修改。",
                    dirty.join("、")
                ))
                .cancel("continue", "继续编辑")
                .destructive("discard", "放弃并关闭")
                .action("keep-drafts", "保留草稿并关闭")
                .close_on_escape(true);
            await_shell_modal(
                &self.owner,
                self.modal.clone(),
                || {
                    nsh_platform_windows::show_recovered_draft_dialog(
                        &self.draft_dialog_host,
                        dialog,
                        false,
                    )
                },
                move |result| {
                    use nsh_platform_windows::RecoveredDraftChoice::{Discard, KeepDrafts};
                    match result {
                        Ok(Some(KeepDrafts)) => s.close_with_drafts(),
                        Ok(Some(Discard)) => s.finish_close(true),
                        Ok(_) => s.restore_editor_focus(),
                        Err(error) => {
                            s.notice.set(format!("未能确认关闭窗口 · {error}"));
                            s.restore_editor_focus();
                        }
                    }
                },
            );
            return;
        }
        await_shell_modal(
            &self.owner,
            self.modal.clone(),
            || {
                nsh_base::alert_dialog()
                    .title("关闭前保留未保存内容")
                    .description(format!(
                        "{}\n关闭将丢失这些未保存的修改。",
                        dirty.join("、")
                    ))
                    .cancel("cancel", "继续编辑")
                    .destructive("discard", "放弃并关闭")
                    .close_on_escape(true)
                    .show()
            },
            move |result| match result.ok().and_then(|r| r.action).as_deref() {
                Some("discard") => s.finish_close(true),
                _ => s.restore_editor_focus(),
            },
        );
    }
    fn close_with_drafts(self: &Rc<Self>) {
        let shell = self.clone();
        self.modal.set(true);
        self.notice.set("正在保留草稿…".into());
        self.owner.run(|| {
            spawn(async move {
                let result = session_recovery::finish_retaining_drafts(&shell).await;
                shell.modal.set(false);
                match result {
                    Ok(()) => shell.window.close(),
                    Err(error) => {
                        shell.notice.set(format!("草稿未能保留 · {error}"));
                        shell.restore_editor_focus();
                    }
                }
            })
        });
    }
    fn finish_close(self: &Rc<Self>, discard_dirty: bool) {
        match session_recovery::finish(self, discard_dirty) {
            Ok(()) => self.window.close(),
            Err(error) if discard_dirty => self.explain("无法更新恢复记录", &error.to_string()),
            Err(error) => {
                log::warn!("关闭时未能写入会话记录：{error}");
                self.window.close();
            }
        }
    }
    fn close_tab(self: &Rc<Self>, id: u64) {
        if self.modal.get() {
            return;
        }
        if self.saving_explicitly.get() {
            self.notice.set("保存完成后可关闭标签".into());
            return;
        }
        if self.auto_saving.get() == Some(id) {
            self.notice.set("自动保存完成后可关闭此标签".into());
            return;
        }
        let Some(doc) = self.docs.with(|ds| ds.iter().find(|d| d.id == id).cloned()) else {
            return;
        };
        if doc.gate.busy() {
            self.notice.set("请先完成或取消中文组合".into());
            return;
        }
        if let Some(second) = self.split.get().filter(|d| d.id == id) {
            self.docs.update(|ds| {
                if let Some(d) = ds.iter_mut().find(|d| d.id == id) {
                    *d = second;
                }
            });
            self.split.set(None);
            self.second_active.set(false);
            self.active.set(id);
            return;
        }
        if doc.needs_close_confirmation() {
            if doc.large.is_some() || doc.source.is_recovered_draft() {
                self.confirm_recovered_close(doc);
                return;
            }
            let s = self.clone();
            await_shell_modal(
                &self.owner,
                self.modal.clone(),
                || {
                    nsh_base::alert_dialog()
                        .title("关闭未保存标签")
                        .description(format!(
                            "{} 尚未保存。可以继续编辑，或明确放弃内容。",
                            doc.name()
                        ))
                        .cancel("cancel", "继续编辑")
                        .destructive("discard", "放弃并关闭")
                        .close_on_escape(true)
                        .show()
                },
                move |result| {
                    if result.is_ok_and(|r| r.action.as_deref() == Some("discard")) {
                        match session_recovery::remove_closed_tab(&s, id) {
                            Ok(()) => s.remove(id),
                            Err(error) => s.explain("无法更新恢复记录", &error.to_string()),
                        }
                    }
                    s.restore_editor_focus();
                },
            );
        } else {
            self.remove(id);
            session_recovery::checkpoint(self, true);
        }
    }

    fn reopen_closed_tab(self: &Rc<Self>) {
        let closed = self.closed.borrow_mut().pop();
        match closed {
            Some(ClosedTab::Document(doc)) => {
                // Save As can bind a plain-text path just before the tab closes.
                // The retained editor can reconcile its selection before mounting.
                doc.language_mode
                    .set(source_highlight::LanguageMode::Automatic);
                if !doc.is_markdown() && doc.displayed_rich() {
                    doc.gate.to_source();
                }
                let id = doc.id;
                self.docs.update(|docs| docs.push(doc));
                self.activate_primary(id);
                self.restore_editor_focus();
            }
            Some(ClosedTab::File(path)) => self.open(&path),
            None => self.notice.set("没有已关闭标签".into()),
        }
    }

    fn remove(&self, id: u64) {
        self.remove_with_reopen(id, None);
    }
    fn remove_with_reopen(&self, id: u64, reopen: Option<ClosedTab>) {
        if self
            .recovery_split
            .borrow()
            .as_ref()
            .is_some_and(|(_, split)| split.id == id)
        {
            self.recovery_split.borrow_mut().take();
        }
        if self.split.with(|d| d.as_ref().is_some_and(|d| d.id == id)) {
            self.split.set(None);
            self.second_active.set(false);
        }
        self.docs.update(|ds| {
            if let Some(at) = ds.iter().position(|d| d.id == id) {
                let doc = ds.remove(at);
                if let Some(large) = &doc.large {
                    large.close();
                }
                let reopen = reopen.or_else(|| {
                    if doc.large.is_some()
                        || (doc.source.disk_len() >= LARGE_BYTES
                            && !doc.source.is_dirty().unwrap_or(true))
                    {
                        doc.path.get().map(ClosedTab::File)
                    } else {
                        None
                    }
                });
                self.closed
                    .borrow_mut()
                    .push(reopen.unwrap_or(ClosedTab::Document(doc)));
            }
        });
        if self.active.get() == id {
            self.active
                .set(self.docs.with(|ds| ds.last().map_or(0, |d| d.id)));
        }
        if self.docs.with(|ds| ds.is_empty()) {
            self.add_blank();
        }
    }
    fn find(self: &Rc<Self>, previous: bool) {
        find_panel::navigate(self, previous);
    }
    fn source_action(&self, command: EditorCommand) -> Result<(), String> {
        let doc = self.current().ok_or("没有活动文档")?;
        if command == EditorCommand::Undo || command == EditorCommand::Redo {
            return doc.gate.shell_history(command == EditorCommand::Undo);
        }
        if matches!(
            command,
            EditorCommand::SelectNextOccurrence
                | EditorCommand::SelectAllOccurrences
                | EditorCommand::DuplicateLinesDown
                | EditorCommand::SingleSelection
        ) {
            let transferred = doc.gate.rich_mode.get();
            if doc.gate.rich_mode.get() {
                doc.gate.to_source();
                if doc.gate.rich_mode.get() {
                    return Err(doc.gate.status.get());
                }
            }
            let result = match command {
                EditorCommand::SelectNextOccurrence => doc.source.select_next_match(false),
                EditorCommand::SelectAllOccurrences => doc.source.select_next_match(true),
                EditorCommand::DuplicateLinesDown => doc.source.duplicate_line(),
                _ => doc.source.clear_extra_selections(),
            };
            if result.is_ok()
                && std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1"))
            {
                if let Ok(snapshot) = doc.source.snapshot() {
                    log::info!(
                        "TX_SHELL_SELECTION command={command:?} revision={} epoch={} count={}",
                        snapshot.revision,
                        snapshot.view_epoch,
                        snapshot.selections.ranges.len()
                    );
                }
            }
            if transferred && result.is_ok() {
                self.notice
                    .set("此操作已切换到纯文本；继续使用同一正文和撤销历史。".into());
            }
            return result;
        }
        if doc.gate.rich_mode.get() {
            return Err("请先切换到纯文本再执行此操作；当前富文本与选区已保留。".into());
        }
        let api = doc
            .reference
            .api::<EditorApi>()
            .ok_or("源码编辑区尚未就绪")?;
        api.run(command);
        api.focus();
        Ok(())
    }
    fn split_editor(self: &Rc<Self>, down: bool) {
        if self.split.get().is_some() {
            self.notice
                .set("继续新建编辑组尚未完成，已保留当前两组和原布局".into());
            return;
        }
        let Some(doc) = self.current() else {
            return;
        };
        if doc.gate.rich_mode.get() {
            doc.gate.to_source();
            if doc.gate.rich_mode.get() {
                self.notice.set(doc.gate.status.get());
                return;
            }
        }
        if self.mount_split(&doc, down).is_some() {
            self.recovery_split.borrow_mut().take();
            self.second_active.set(true);
            self.notice.set(SAME_DOCUMENT_SPLIT_NOTICE.into());
        }
    }

    fn mount_split(self: &Rc<Self>, doc: &Rc<Document>, down: bool) -> Option<Rc<Document>> {
        if !doc.editable_body_ready() || self.split.get().is_some() {
            return None;
        }
        let second = match self.secondary_document_view(doc) {
            Ok(second) => second,
            Err(e) => {
                self.explain("无法拆分", &e);
                return None;
            }
        };
        self.split_share.set(splitter::EQUAL_SHARE);
        self.split.set(Some(second.clone()));
        self.split_down.set(down);
        Some(second)
    }

    fn secondary_document_view(&self, doc: &Rc<Document>) -> Result<Rc<Document>, String> {
        let source = doc.source.sibling_source()?;
        let rich = source.sibling()?;
        let gate = ModeGate::new_with_document_path(source.clone(), rich, doc.path);
        let reference = component_ref::<Editor>();
        let rich_reference = component_ref::<nsh_base::rich_editor::view::RichEditor>();
        let controls = RichControlSet::new(&gate, &source);
        let wrap = signal(doc.wrap.get());
        Ok(Rc::new(Document {
            id: doc.id,
            path: doc.path,
            language_mode: doc.language_mode,
            source,
            gate,
            large: None,
            reference,
            source_editor_laid_out: signal(false),
            editing_focus: signal(None),
            rich_reference,
            controls,
            frontmatter: frontmatter_card::State::new(),
            wrap,
            tab_size: doc.tab_size,
            retained_scroll: signal(None),
            auto_save: doc.auto_save.clone(),
            pending_mode: signal(None),
            import_complete: Cell::new(doc.import_complete.get()),
            body: element_ref(),
        }))
    }
    fn focus_group(&self, index: u8) {
        self.zen_exit.reset();
        if index > 2 {
            self.notice
                .set(format!("编辑组 {index} 不存在，未创建新文档"));
            return;
        }
        if index == 2 && self.split.get().is_none() {
            self.notice.set("编辑组 2 不存在，未创建新文档".into());
            return;
        }
        let next = if index == 2 {
            self.split.get()
        } else {
            self.primary()
        };
        self.leave_editor_document(next.map(|doc| doc.id));
        self.show_documents();
        self.second_active.set(index == 2);
        if let Some(doc) = self.current() {
            if doc.gate.rich_mode.get() {
                if let Some(api) = doc
                    .rich_reference
                    .api::<nsh_base::rich_editor::view::RichEditorApi>()
                {
                    api.focus();
                }
            } else if let Some(api) = doc.reference.api::<EditorApi>() {
                api.focus();
            }
        }
    }
    fn focus_active_page(&self) {
        if self.settings_active() {
            self.settings_view.focus();
        } else {
            self.focus_group(if self.second_active.get() { 2 } else { 1 });
        }
    }
    fn restore_editor_focus(self: &Rc<Self>) {
        self.focus_active_page();
        let s = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                s.focus_active_page();
            })
        });
    }
    fn panel_composing(&self) -> bool {
        let panel = self.panel.get();
        (self.settings_active() && self.settings_view.composing())
            || (is_quick_panel(&panel) && self.quick_composing.get())
            || (panel == goto_line::PANEL && self.goto_line.composing())
            || (panel == language_picker::PANEL && self.language_picker.composing())
            || (panel == text_transform_panel::PANEL && self.text_transform.composing())
            || (panel == "folder" && self.search_composing.get())
            || (find_panel::is_open(&panel) && self.find_panel.editing())
            || self
                .current()
                .is_some_and(|doc| doc.controls.equation_composing.get())
    }

    fn escape_blocked(&self) -> bool {
        self.modal.get()
            || self.panel_composing()
            || self
                .current()
                .is_some_and(|d| d.gate.busy() || d.controls.open())
    }

    fn zen_source_escape(&self) -> bool {
        self.zen.get()
            && self.panel.get().is_empty()
            // A newer binding would mask the Editor's selection collapse.
            && self.current().is_some_and(|doc| {
                !doc.gate.rich_mode.get() && doc.source.has_single_caret()
            })
    }

    fn handle_rich_escape(self: &Rc<Self>, document: u64, second: bool) {
        if self.zen.get()
            && self.second_active.get() == second
            && self
                .current()
                .is_some_and(|doc| doc.id == document && doc.gate.rich_mode.get())
        {
            self.handle_escape();
        }
    }

    fn handle_escape(self: &Rc<Self>) {
        if self.escape_blocked() {
            self.zen_exit.escape(None, true);
            return;
        }
        if self.panel.get() == goto_line::PANEL {
            self.zen_exit.escape(None, true);
            goto_line::escape(self);
        } else if self.panel.get() == language_picker::PANEL {
            self.zen_exit.escape(None, true);
            language_picker::escape(self);
        } else if self.panel.get() == text_transform_panel::PANEL {
            self.zen_exit.escape(None, true);
            text_transform_panel::escape(self);
        } else if !self.panel.get().is_empty() {
            self.zen_exit.escape(None, true);
            self.close_panel();
        } else if self.toolbox_visible() {
            self.dismiss_toolbox();
        } else {
            let stamp = self.zen.get().then(|| self.zen_stamp()).flatten();
            match self.zen_exit.escape(stamp, false) {
                crate::zen_state::EscapeAction::Exit => self.set_zen(false),
                crate::zen_state::EscapeAction::Armed => {
                    self.notice.set(fullscreen_zen::ESC_HINT.into())
                }
                crate::zen_state::EscapeAction::Ignored => {}
            }
        }
    }

    fn close_panel(self: &Rc<Self>) {
        let panel = self.panel.get();
        if is_quick_panel(&panel) {
            self.hide_quick();
            self.focus_quick_origin();
            return;
        }
        let owned_editor_panel = find_panel::is_open(&panel)
            || matches!(
                panel.as_str(),
                goto_line::PANEL | text_transform_panel::PANEL | language_picker::PANEL
            );
        if panel == line_endings::PANEL {
            self.line_endings_target.set(None);
        }
        let previous = owned_editor_panel.then(|| self.current()).flatten();
        if panel == language_picker::PANEL
            && let Some(doc) = &previous
        {
            doc.auto_save.finish_control_interaction();
        }
        let second = self.second_active.get();
        self.find_panel.close();
        self.zen_exit.reset();
        self.cancel_quick(false);
        self.panel.set(String::new());
        if let Some(doc) = previous {
            let focus_epoch = self.goto_line.focus_epoch();
            self.focus_active_page();
            let shell = Rc::downgrade(self);
            self.owner.run(|| {
                spawn(async move {
                    let _ = next_frame().await;
                    if let Some(shell) = shell.upgrade()
                        && shell.panel.get().is_empty()
                        && !shell.modal.get()
                        && (!matches!(
                            panel.as_str(),
                            goto_line::PANEL | text_transform_panel::PANEL | language_picker::PANEL
                        ) || shell.goto_line.focus_epoch() == focus_epoch)
                        && shell.second_active.get() == second
                        && shell
                            .current()
                            .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                    {
                        shell.focus_active_page();
                    }
                })
            });
        } else if !owned_editor_panel {
            self.restore_editor_focus();
        }
    }
    fn close_quick_on_press_outside(self: &Rc<Self>, workbench_focused: Signal<bool>) {
        if !is_quick_panel(&self.panel.get()) {
            return;
        }
        let generation = self.quick_generation.get();
        self.hide_quick();

        // Keep the focus assigned by this press. A press on blank space
        // clears the search field without giving focus to another control.
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if let Some(shell) = shell.upgrade()
                    && shell.quick_generation.get() == generation
                    && !workbench_focused.get()
                    && shell.panel.get().is_empty()
                    && !shell.modal.get()
                    && shell.open_title_menu.get().is_none()
                    && shell.window.state().is_none_or(|window| window.focused)
                {
                    shell.focus_quick_origin();
                }
            });
        });
    }

    fn hide_quick(&self) {
        self.quick_composing.set(false);
        self.find_panel.close();
        self.zen_exit.reset();
        self.cancel_quick(false);
        self.panel.set(String::new());
    }

    fn focus_quick_origin(&self) {
        if !self.settings_active()
            && let Some((id, second)) = self.quick_focus_origin.get()
        {
            let still_open = if second {
                self.split.get()
            } else {
                self.primary()
            };
            if still_open.is_some_and(|doc| doc.id == id) {
                self.focus_group(if second { 2 } else { 1 });
                return;
            }
        }
        self.focus_active_page();
    }
    fn search_folder(self: &Rc<Self>) {
        if self.root.with(Option::is_some) {
            sidebar_search::run_folder(self, false);
        } else {
            find_panel::sidebar_submit(self);
        }
    }

    fn run(self: &Rc<Self>, id: &str) {
        self.run_checked(id, |shell| shell.run_ready(id));
    }
    fn run_checked(self: &Rc<Self>, id: &str, action: impl FnOnce(&Rc<Self>)) {
        self.zen_exit.reset();
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!("TX_SHELL_COMMAND id={id} modal={}", self.modal.get());
        }
        if self.modal.get() || self.panel_composing() {
            return;
        }
        if self.settings_blocks_command(id) {
            return;
        }
        if self.current().is_some_and(|d| d.gate.busy()) {
            self.notice.set("请先完成或取消中文组合".into());
            return;
        }
        if let Some(reason) = self.blocked(id) {
            if id == "texzi.view.openPagedPreview" {
                self.notice.set(reason);
                if self.zen.get() {
                    let notice = self.notice;
                    self.owner.run(|| {
                        set_timeout(std::time::Duration::from_secs(3), move || {
                            if notice.with(|value| value == NO_PAGED_PREVIEW) {
                                notice.set(String::new());
                            }
                        });
                    });
                }
                return;
            }
            self.explain("此动作暂不可用", &reason);
            return;
        }
        self.owner.run(|| action(self));
    }
    fn open_quick(self: &Rc<Self>, mode: &str) {
        if !is_quick_panel(&self.panel.get()) {
            self.quick_focus_origin
                .set(self.current().map(|doc| (doc.id, self.second_active.get())));
        }
        self.quick_generation
            .set(self.quick_generation.get().wrapping_add(1));
        self.palette_query.set(String::new());
        self.quick_scope.set(QuickScope::All);
        let same_mode = self.panel.get() == mode;
        if !same_mode {
            self.quick_composing.set(false);
        }
        if quick_lists_files(mode) {
            self.quick_files.set(vec![]);
            self.quick_notice.set("正在准备文件候选".into());
        }
        if !same_mode {
            self.panel.set(mode.into());
        } else if quick_lists_files(mode) {
            self.start_quick(self.root.get());
        }
        if same_mode && let Some(api) = self.quick_command.api::<nsh_base::CommandApi>() {
            api.focus();
        }
    }
    fn run_ready(self: &Rc<Self>, id: &str) {
        if let Some(option) = find_panel::Toggle::command(id) {
            find_panel::change(self, option);
            return;
        }
        if crate::rich_commands::handles(id) {
            self.markdown_command(id);
            return;
        }
        match id {
            "texzi.find.inFolder"=>{self.toolbox_open.set(false); self.drawer().set(true); self.panel.set("folder".into());},
            "texzi.file.new"=>self.add_blank(),"texzi.file.open"=>self.pick(false),"texzi.folder.open"=>self.pick(true),
            "texzi.file.save" => self.save(false,false),
            "texzi.file.saveAs" => self.save(false,true),
            line_endings::COMMAND => line_endings::open(self),
            "texzi.file.saveAll" => self.save(true,false),
            "texzi.folder.close"=>self.close_workspace(),
            "texzi.window.close"=>self.close_window(),"texzi.tab.close"=>if self.settings_active(){self.dismiss_settings(true);}else if self.second_active.get(){self.leave_second_group();}else{self.close_tab(self.active.get());},
            "texzi.window.new"=>match session_recovery::spawn_blank_window(){Ok(())=>self.notice.set("已启动新的 texzi 窗口".into()),Err(e)=>self.explain("新建窗口失败",&e.to_string())},
            "texzi.group.splitRight"|"texzi.group.splitDown"=>self.split_editor(id.ends_with("Down")),
            "texzi.group.joinAll"=>{self.leave_second_group();self.notice.set("已合并为单组；同一文档内容与历史保持不变".into());},
            "texzi.tab.reopenClosed"=>self.reopen_closed_tab(),
            "texzi.tab.next"|"texzi.tab.previous" => self.step_document_tab(id.ends_with("next")),
            "texzi.sidebar.toggle"=>if self.toolbox_visible(){self.dismiss_toolbox()}else{self.drawer().update(|v|*v=!*v)},"texzi.editor.toggleWrap"=>if let Some(doc)=self.current(){let wrap=!self.source_wrap(&doc);doc.wrap.set(Some(wrap));self.notice.set(if wrap{"当前纯文本视图：自动换行已开启"}else{"当前纯文本视图：自动换行已关闭"}.into());},
            "texzi.view.toggleZen"=>self.toggle_zen(),
            "texzi.view.exitZen"=>self.set_zen(false),
            "texzi.view.toggleFullScreen"=>self.toggle_plain_full_screen(),
            "texzi.commandPalette.open"=>self.open_quick("commands"),
            "texzi.navigation.spotlight"=>self.open_quick("spotlight"),
            "texzi.navigation.quickOpen"=>self.open_quick("files"),
            "texzi.settings.open"=>{self.settings_view.open_appearance();self.open_settings(true);},
            "texzi.view.openPagedPreview"=>large_file::show_current_page(self),
            goto_line::COMMAND => goto_line::open(self),
            text_transform_panel::COMMAND => text_transform_panel::open(self),
            crate::rich_links::OPEN_COMMAND => if let Some(doc) = self.current()
                && let Err(message) = doc.gate.open_current_link()
            {
                self.notice.set(message);
            },
            "texzi.group.focusIndex"=>self.panel.set("groups".into()),
            "texzi.markdown.toggleSource"=>if let Some(doc)=self.current(){let target = !doc.displayed_rich(); self.choose_editor_mode(doc, target);},
            "texzi.find.open"|"texzi.find.replaceOpen"=>find_panel::open(self,id.ends_with("replaceOpen")),
            "texzi.find.next"=>self.find(false),"texzi.find.previous"=>self.find(true),"texzi.find.close"=>self.close_panel(),
            "texzi.find.replaceOne"|"texzi.find.replaceAll"=>find_panel::replace(self,id.ends_with("All")),
            "texzi.multicursor.selectAllOccurrences" if find_panel::is_open(&self.panel.get())=>find_panel::select_all(self),
            "texzi.find.selectAllMatches"=>find_panel::select_all(self),
            "texzi.appearance.light"=>self.set_theme("light"),"texzi.appearance.dark"=>self.set_theme("dark"),
            "texzi.help.guide"=>self.explain("使用说明","文件菜单可新建、打开、保存和另存文档。左侧文字工具箱提供编辑、查找和替换。外观菜单提供侧栏、自动换行和主题。\nCtrl+K 打开统一搜索。Ctrl+Shift+O 打开文件夹，Ctrl+[ 显示或隐藏侧边栏，Ctrl+Shift+\\ 向下拆分，Ctrl+, 定位外观主题设置。Ctrl+E 在活动 Markdown 正文切换富文本／纯文本。F11 进入或退出专注模式，也可连按两次 Esc 退出。\n文内查找：Ctrl+F 打开、F3 或 Shift+F3 前后查找。可限定整词、大小写和打开前的选区。富文本普通查找匹配可见正文，正则和替换使用纯文本视图。\n正则采用 PCRE2 的 UTF/UCP 规则，多行锚点默认开启；点号默认不跨换行。替换支持 $&、$0、$1–$99、${name} 和 $$。全部替换可一次撤销。编辑器右上可切换纯文本和富文本。"),
            "texzi.help.about"=>self.explain("关于 texzi","texzi\n为日常文字、Markdown 与代码片段设计的 Windows 原生文本编辑器。"),
            _=>if let Some(command)=source_command(id){if let Err(e)=self.source_action(command){self.notice.set(e);}},
        }
    }
    fn markdown_body_accepts_mode_key(&self) -> bool {
        !self.modal.get()
            && self.panel.with(String::is_empty)
            && self.open_title_menu.with(Option::is_none)
            && self.current().is_some_and(|doc| {
                doc.is_markdown()
                    && doc.editable_body_ready()
                    && doc.editing_focus.get() == Some(doc.displayed_rich())
                    && doc.pending_mode.get().is_none()
                    && !doc.gate.busy()
                    && !doc.controls.open()
            })
    }

    fn choose_editor_mode(self: &Rc<Self>, doc: Rc<Document>, rich: bool) {
        if self.modal.get() || doc.gate.busy() || !doc.editable_body_ready() || !doc.is_markdown() {
            return;
        }
        self.zen_exit.reset();
        self.request_mode(doc, rich);
    }

    fn request_mode(self: &Rc<Self>, doc: Rc<Document>, target_rich: bool) {
        self.request_mode_with_position(doc, target_rich, false);
    }

    fn contains_view(&self, doc: &Rc<Document>) -> bool {
        self.docs
            .with(|docs| docs.iter().any(|entry| Rc::ptr_eq(entry, doc)))
            || self
                .split
                .with(|entry| entry.as_ref().is_some_and(|entry| Rc::ptr_eq(entry, doc)))
    }

    fn request_mode_with_position(
        self: &Rc<Self>,
        doc: Rc<Document>,
        target_rich: bool,
        restore_position: bool,
    ) {
        if target_rich
            && (!doc.is_markdown() || doc.source.disk_len() > large_file::SOURCE_ONLY_BYTES)
        {
            return;
        }
        if doc.pending_mode.get().is_some() || doc.gate.rich_mode.get() == target_rich {
            return;
        }
        let focus_epoch = self.goto_line.focus_epoch();
        let retiring_rich = !target_rich && !doc.is_markdown();
        doc.pending_mode.set(Some(target_rich));
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                wait_for_editor_frame(doc.body).await;
                let still_open = || {
                    shell.contains_view(&doc)
                        && (!target_rich || doc.is_markdown())
                        && (!retiring_rich || !doc.is_markdown())
                };
                // A Save As can finish after the user has begun composing again.
                while !target_rich && !doc.is_markdown() && doc.gate.busy() && still_open() {
                    let _ = next_frame().await;
                }
                if still_open() {
                    let retiring_focus =
                        (retiring_rich && doc.displayed_rich() && doc.gate.session().is_focused())
                            .then(|| shell.goto_line.focus_epoch());
                    let viewport_top = doc.viewport_caret_top();
                    let trace = std::env::var_os("TEXZI_TRACE_IME").as_deref()
                        == Some(std::ffi::OsStr::new("1"));
                    if trace {
                        doc.trace_mode_view("before");
                    }
                    if target_rich {
                        doc.gate.to_rich_in_background(&still_open).await;
                    } else {
                        doc.gate.to_source();
                    }
                    if doc.gate.rich_mode.get() == target_rich {
                        wait_for_editor_frame(doc.body).await;
                        if !still_open() {
                            doc.pending_mode.set(None);
                            return;
                        }
                        let active = shell
                            .current()
                            .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                            && shell.goto_line.focus_epoch() == focus_epoch
                            && !shell.modal.get()
                            && shell.panel.get().is_empty()
                            && (!retiring_rich || retiring_focus == Some(focus_epoch));
                        if target_rich {
                            if let Some(api) = doc.rich_reference.api::<RichEditorApi>() {
                                if restore_position {
                                    session_recovery::apply_scroll(&doc, true);
                                } else {
                                    api.reveal_primary_caret(viewport_top);
                                }
                                if active {
                                    api.focus();
                                }
                            }
                        } else if let Some(api) = doc.reference.api::<EditorApi>() {
                            api.reveal_primary_caret(viewport_top);
                            if active {
                                api.focus();
                            }
                        }
                        if trace {
                            let trace_doc = doc.clone();
                            spawn(async move {
                                for _ in 0..10 {
                                    let _ = next_frame().await;
                                    if trace_doc.viewport_caret_top().is_some() {
                                        break;
                                    }
                                }
                                trace_doc.trace_mode_view("after");
                            });
                        }
                    }
                }
                doc.pending_mode.set(None);
            });
        });
    }

    fn show_format_menu(
        self: &Rc<Self>,
        doc: Rc<Document>,
        second: bool,
        anchor: ElementRef,
        button_focused: Rc<Cell<bool>>,
    ) {
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let Some(bounds) = anchor.measure().await else {
                    return;
                };
                let can_open = || {
                    !shell.settings_active()
                        && shell.second_active.get() == second
                        && shell
                            .current()
                            .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                        && doc.displayed_rich()
                        && doc.pending_mode.get().is_none()
                        && !shell.escape_blocked()
                };
                if !can_open() {
                    return;
                }
                let items = FORMAT_ACTIONS
                    .iter()
                    .map(|&(label, action)| {
                        let shell = shell.clone();
                        let doc = doc.clone();
                        MenuItem::new(label).on_select(move || shell.format_action(&doc, action))
                    })
                    .collect();
                shell.zen_exit.reset();
                popup_menu_at(
                    items,
                    point(bounds.page.x, bounds.page.y + bounds.frame.size.height),
                )
                .await;
                if button_focused.get()
                    && can_open()
                    && shell.panel.get().is_empty()
                    && shell.window.state().is_some_and(|state| state.focused)
                    && let Some(editor) = doc.rich_reference.api::<RichEditorApi>()
                {
                    editor.focus();
                }
            });
        });
    }

    fn show_tab_size_menu(self: &Rc<Self>, doc: Rc<Document>, anchor: ElementRef) {
        let shell = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let Some(bounds) = anchor.measure().await else {
                    return;
                };
                if !shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                    || doc.gate.busy()
                {
                    return;
                }
                let selected = doc.tab_size.get();
                let entries = std::iter::once(None)
                    .chain((1..=8).map(Some))
                    .map(|width| {
                        let label = width
                            .map_or_else(|| "继承设置".to_owned(), |width| format!("{width} 列"));
                        let label = if width == selected {
                            format!("✓ {label}")
                        } else {
                            label
                        };
                        let doc = doc.clone();
                        let shell = shell.clone();
                        MenuItem::new(label).on_select(move || {
                            if shell
                                .current()
                                .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                                && !doc.gate.busy()
                            {
                                doc.tab_size.set(width);
                                shell.restore_editor_focus();
                            }
                        })
                    })
                    .collect();
                shell.zen_exit.reset();
                let _ = popup_menu_at(entries, point(bounds.page.x, bounds.page.y));
            });
        });
    }

    fn format_action(self: &Rc<Self>, doc: &Rc<Document>, action: FormatAction) {
        if !doc.gate.rich_mode.get()
            || !self
                .current()
                .is_some_and(|current| Rc::ptr_eq(&current, doc))
        {
            return;
        }
        use crate::rich_projection::ResourceKind;
        let result = match action {
            FormatAction::Command(id) => return self.run(id),
            FormatAction::Paragraph => doc.controls.blocks.begin(),
            FormatAction::Link => doc.controls.resources.begin(ResourceKind::Link),
            FormatAction::Image => doc.controls.resources.begin(ResourceKind::Image),
            FormatAction::Table => doc.controls.table.begin(),
            FormatAction::CodeLanguage => doc.controls.code.begin(),
            FormatAction::ExitCode => doc.controls.code.exit(),
            FormatAction::Indent(outdent) => doc.controls.code.indent(outdent),
        };
        if let Err(error) = result {
            doc.gate.status.set(error.clone());
            self.notice.set(error);
        }
        if !doc.controls.open() {
            self.restore_editor_focus();
        }
    }
    fn markdown_command(self: &Rc<Self>, id: &str) {
        let Some(doc) = self.current() else { return };
        let outcome = crate::rich_commands::run(&doc.gate, &doc.source, id, true);
        let result = match outcome {
            Ok(crate::rich_commands::Outcome::Applied { .. }) => {
                self.notice.set(String::new());
                self.restore_editor_focus();
                Ok(())
            }
            Ok(crate::rich_commands::Outcome::Form(request)) => doc.controls.begin(request),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            doc.gate.status.set(error.clone());
            self.notice.set(error);
        }
    }
}
pub(crate) fn supported(id: &str) -> bool {
    find_panel::Toggle::command(id).is_some()
        || crate::rich_commands::handles(id)
        || source_command(id).is_some()
        || matches!(
            id,
            "texzi.file.new"
                | "texzi.file.open"
                | "texzi.file.save"
                | "texzi.file.saveAs"
                | line_endings::COMMAND
                | "texzi.file.saveAll"
                | "texzi.folder.open"
                | "texzi.folder.close"
                | "texzi.window.new"
                | "texzi.window.close"
                | "texzi.tab.close"
                | "texzi.tab.reopenClosed"
                | "texzi.tab.next"
                | "texzi.tab.previous"
                | "texzi.sidebar.toggle"
                | "texzi.editor.toggleWrap"
                | "texzi.view.toggleZen"
                | "texzi.view.exitZen"
                | "texzi.view.toggleFullScreen"
                | "texzi.commandPalette.open"
                | "texzi.navigation.spotlight"
                | "texzi.navigation.quickOpen"
                | "texzi.settings.open"
                | "texzi.view.openPagedPreview"
                | "texzi.navigation.gotoLine"
                | text_transform_panel::COMMAND
                | crate::rich_links::OPEN_COMMAND
                | "texzi.group.splitRight"
                | "texzi.group.splitDown"
                | "texzi.group.joinAll"
                | "texzi.group.focusIndex"
                | "texzi.markdown.toggleSource"
                | "texzi.find.open"
                | "texzi.find.replaceOpen"
                | "texzi.find.next"
                | "texzi.find.previous"
                | "texzi.find.close"
                | "texzi.find.inFolder"
                | "texzi.find.replaceOne"
                | "texzi.find.replaceAll"
                | "texzi.find.selectAllMatches"
                | "texzi.appearance.light"
                | "texzi.appearance.dark"
                | "texzi.help.guide"
                | "texzi.help.about"
        )
}
fn line_column(value: &str) -> Result<(usize, usize), String> {
    let value = value.trim();
    let (line, column) = value.split_once(':').map_or((value, "1"), |pair| pair);
    let parse = |value: &str| value.trim().parse::<usize>().ok().filter(|n| *n > 0);
    match (parse(line), parse(column)) {
        (Some(line), Some(column)) => Ok((line, column)),
        _ => Err("请输入从 1 开始的行或行:列，例如 12 或 12:8".into()),
    }
}
fn document_action(id: &str) -> bool {
    find_panel::Toggle::command(id).is_some()
        || source_command(id).is_some()
        || crate::rich_commands::handles(id)
        || matches!(
            id,
            "texzi.file.save"
                | "texzi.file.saveAs"
                | line_endings::COMMAND
                | "texzi.find.open"
                | "texzi.find.replaceOpen"
                | "texzi.find.next"
                | "texzi.find.previous"
                | "texzi.find.replaceOne"
                | "texzi.find.replaceAll"
                | "texzi.find.selectAllMatches"
                | "texzi.editor.toggleWrap"
                | "texzi.navigation.gotoLine"
                | text_transform_panel::COMMAND
                | crate::rich_links::OPEN_COMMAND
                | "texzi.markdown.toggleSource"
                | "texzi.view.toggleZen"
                | "texzi.group.splitRight"
                | "texzi.group.splitDown"
                | "texzi.group.joinAll"
        )
}

fn source_command(id: &str) -> Option<EditorCommand> {
    use EditorCommand::*;
    Some(match id {
        "texzi.edit.undo" => Undo,
        "texzi.edit.redo" => Redo,
        "texzi.edit.cut" => Cut,
        "texzi.edit.copy" => Copy,
        "texzi.edit.paste" | "texzi.edit.pastePlain" => Paste,
        "texzi.edit.selectAll" => SelectAll,
        "texzi.edit.copyLineDown" => DuplicateLinesDown,
        "texzi.edit.copyLineUp" => DuplicateLinesUp,
        "texzi.edit.moveLineUp" => MoveLinesUp,
        "texzi.edit.moveLineDown" => MoveLinesDown,
        "texzi.edit.deleteLine" => DeleteLine,
        "texzi.edit.insertLineAbove" => NewlineAbove,
        "texzi.edit.insertLineBelow" => NewlineBelow,
        "texzi.edit.indent" => Indent,
        "texzi.edit.outdent" => Outdent,
        "texzi.selection.line" => SelectLine,
        "texzi.multicursor.addNext" => SelectNextOccurrence,
        "texzi.multicursor.selectAllOccurrences" => SelectAllOccurrences,
        "texzi.multicursor.above" => AddCaretAbove,
        "texzi.multicursor.below" => AddCaretBelow,
        "texzi.multicursor.undo" => UndoSelection,
        "texzi.multicursor.clear" => SingleSelection,
        _ => return None,
    })
}
fn editor(s: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let spacing = s.settings.clone();
    let spacing_gate = doc.gate.clone();
    effect(move || {
        let enabled = spacing
            .effective(settings::MARKDOWN_AUTO_CJK_SPACING, None)
            .0
            .as_bool()
            .unwrap_or_default();
        spacing_gate.set_auto_cjk_spacing(enabled);
    });
    let history_shell = Rc::downgrade(&s);
    let history_doc = Rc::downgrade(&doc);
    doc.gate.bind_history_pane(s.owner, move || {
        let (Some(shell), Some(pane)) = (history_shell.upgrade(), history_doc.upgrade()) else {
            return false;
        };
        shell.second_active.get() == second
            && pane.pending_mode.get().is_none()
            && !shell.modal.get()
            && shell.current().is_some_and(|d| Rc::ptr_eq(&d, &pane))
    });
    provide_context(doc.source.buffer());
    let document = doc.id;
    let reference = doc.reference;
    let rich_reference = doc.rich_reference;
    let rich_mode = doc.gate.rich_mode;
    let rich = doc.gate.clone();
    let source = doc.gate.clone();
    let wrap_doc = doc.clone();
    let wrap_shell = s.clone();
    let tab_shell = s.clone();
    let tab_doc = doc.clone();
    let size_shell = s.clone();
    let height_shell = s.clone();
    let font_shell = s.clone();
    let map_shell = s.clone();
    let map_source = doc.source.clone();
    let map_document = doc.clone();
    let lines_shell = s.clone();
    let folder_match = s.folder_match;
    let current_panel = s.panel;
    let folder_source = doc.source.clone();
    let finder = s.clone();
    let find_doc = doc.clone();
    let body = doc.body;
    let source_focus = s.second_active;
    let rich_focus = s.second_active;
    let rich_focus_shell = s.clone();
    let rich_focus_doc = doc.clone();
    let source_focus_shell = s.clone();
    let source_focus_doc = doc.clone();
    let rich_restore = doc.clone();
    let source_restore = doc.clone();
    let settings_tab = s.settings_tab;
    let block_controls = doc.controls.blocks.clone();
    let resource_controls = doc.controls.resources.clone();
    let code_controls = doc.controls.code.clone();
    let image_document_path = doc.path;
    let controls_owner = s.owner;
    let controls_shell = s.clone();
    let show_path = doc.clone();
    let breadcrumb_doc = doc.clone();
    let breadcrumb_shell = s.clone();
    let path = doc.path;
    let root = s.root;
    let zen_doc = doc.clone();
    let status_doc = doc.clone();
    let mode_doc = doc.clone();
    let zen = s.zen;
    let format_doc = doc.clone();
    let format_shell = s.clone();
    let markdown_doc = doc.clone();
    let markdown = computed(move || markdown_doc.is_markdown());
    let column_shell = s.clone();
    let reading_width = computed(move || {
        column_shell
            .zen
            .get()
            .then(|| column_shell.zen_reading_width(rich_mode.get()))
    });
    let paper_width = signal(px(0.0));
    let wide_paper = computed(move || paper_width.get().0 >= 740.0 && !zen.get());
    let right_inset = move || {
        px(if markdown.get() && !zen.get() {
            mode_capsule_width(wide_paper.get()) + 24.0
        } else {
            14.0
        })
    };
    let table_display_width = computed(move || {
        wide_paper
            .get()
            .then(|| px((paper_width.get().0 - 88.0).min(732.0)))
    });

    let content = view()
        .test_id("texzi.editor.reading-column")
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .w(move || {
            reading_width
                .get()
                .map_or_else(|| relative(1.0).into(), Length::from)
        })
        .max_w(relative(1.0))
        .self_center()
        .on_layout(move |bounds: &Bounds<Points>| {
            let width = bounds.size.width;
            if paper_width.get_untracked() != width {
                paper_width.set(width);
            }
        })
        .child(when(
            move || zen.get(),
            move || {
                let zen_doc = zen_doc.clone();
                let saved = zen_doc.clone();
                let dirty = computed(move || {
                    saved.source.track();
                    saved.needs_close_confirmation()
                });
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .mt(px(64.0))
                    .mb(px(12.0))
                    .child(
                        text(move || {
                            path.get()
                                .map(|path| breadcrumb_text(&path, root.get().as_deref()))
                                .unwrap_or_else(|| zen_doc.name())
                        })
                        .text_color(secondary_foreground)
                        .text_size(px(font_size("meta")))
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Middle),
                    )
                    .child(when(
                        move || path.with(Option::is_some),
                        || text("·").text_color(secondary_foreground),
                    ))
                    .child(
                        text(move || match (dirty.get(), path.with(Option::is_some)) {
                            (true, _) => "未保存",
                            (false, true) => "已保存",
                            (false, false) => "",
                        })
                        .text_color(move || {
                            color(if dirty.get() {
                                "warning-fg"
                            } else {
                                "success-fg"
                            })
                        })
                        .text_size(px(font_size("meta")))
                        .flex_shrink_0(),
                    )
            },
        ))
        .child(
            when(rich_mode, move || {
                restore_editor_scroll(rich_restore.clone(), true);
                let session = rich.session();
                effect(move || {
                    crate::rich_images::install(&session, image_document_path.get());
                    crate::raw_block_controls::install(&session);
                    frontmatter_card::install(&session);
                });
                let shell = controls_shell.clone();
                let escape = shell.clone();
                let focus_shell = rich_focus_shell.clone();
                let focus_doc = rich_focus_doc.clone();
                let editing_focus = focus_doc.editing_focus;
                let switching_mode = focus_doc.pending_mode.get_untracked().is_some();
                cleanup(move || {
                    if editing_focus.get_untracked() == Some(true) {
                        editing_focus.set(None);
                    }
                });
                let blur_shell = focus_shell.clone();
                let blur_doc = focus_doc.clone();
                let focus: Rc<dyn Fn()> =
                    Rc::new(move || shell.focus_group(if second { 2 } else { 1 }));
                let material = escape.clone();
                frontmatter_card::provide(
                    rich.clone(),
                    focus_doc.frontmatter,
                    escape.zen,
                    Rc::new(move || material.mode_glass_allowed()),
                );
                crate::raw_block_controls::provide(rich.clone(), controls_owner, focus.clone());
                let table = table_hud::TableHud::new(escape.clone(), focus_doc.clone(), second);
                let slash = rich_slash::SlashPicker::new(escape.clone(), focus_doc.clone(), second);
                let equation = rich_equation::layer(escape.clone(), focus_doc.clone(), second);
                let block_menu = rich_block_menu::handler(
                    escape.clone(), focus_doc.clone(), second, slash.clone(),
                );
                wiki_navigation::bind(&escape, &focus_doc, second);
                let paste_gate = focus_doc.gate.clone();
                let image_document_path = focus_doc.path;
                let rich_escape = table.clone();
                let typography = controls_shell.clone();
                // Use the native view that owns the editor and its viewport tools.
                let focus_scope = element_ref();
                focus_scope.on_focus_in(move || focus_shell.body_focused(&focus_doc, second, true));
                focus_scope.on_focus_out(move || blur_shell.body_blurred(&blur_doc, second, true));
                view()
                    .flex_1()
                    .w_full()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(crate::block_controls::dialog(
                        block_controls.clone(),
                        focus.clone(),
                    ))
                    .child(crate::rich_controls::dialog(
                        resource_controls.clone(),
                        focus.clone(),
                    ))
                    .child(crate::code_controls::dialog(
                        code_controls.clone(),
                        focus.clone(),
                    ))
                    .child(slash.dialog())
                    .child(
                        view()
                            .element_ref(&focus_scope)
                            .test_id("texzi.rich.focus-scope")
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .child(
                                nsh_base::rich_editor::view::rich_editor()
                                    .element_ref(&body)
                                    .component_ref(&rich_reference)
                                    .editor(rich.session())
                                    .outline_folding(true)
                                    .block_drag_handles(true)
                                    .on_block_menu_request(block_menu)
                                    .application_shortcuts({
                                        let mut strokes =
                                            crate::native_menu::application_shortcuts();
                                        strokes.push("mod+e".into());
                                        strokes
                                    })
                                    .classes(move || {
                                        crate::app::rich_classes_for_editor(
                                            wide_paper.get(),
                                            zen.get(),
                                            typography.rich_body_font_size(),
                                        )
                                    })
                                    .table_display_width(move || table_display_width.get())
                                    .auto_focus(move || {
                                        settings_tab.get() != SettingsTab::Active
                                            && rich_focus.get() == second
                                            && !switching_mode
                                    })
                                    .viewport_layer(table.layer(focus))
                                    .bubble_menu(view().items_start().child(slash.layer()).child(equation))
                                    .bubble_menu_placement(nsh_core::overlay::Placement::Bottom)
                                    .on_paste_files(move |files: &nsh_base::rich_editor::view::RichEditorPastedFiles| {
                                        paste_gate.paste_quiet_images(image_document_path, files);
                                    })
                                    .on_unhandled_escape(move |_: &()| {
                                        if !rich_escape.escape_from_body() {
                                            escape.handle_rich_escape(document, second);
                                        }
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .min_h(px(0.0)),
                            ),
                    )
            })
            .otherwise(move || {
                source.source_mounted();
                restore_editor_scroll(source_restore.clone(), false);
                let tab_shell = tab_shell.clone();
                let tab_doc = tab_doc.clone();
                let size_shell = size_shell.clone();
                let height_shell = height_shell.clone();
                let font_shell = font_shell.clone();
                let focus_shell = source_focus_shell.clone();
                let focus_doc = source_focus_doc.clone();
                let laid_out = focus_doc.source_editor_laid_out;
                let editing_focus = focus_doc.editing_focus;
                let switching_mode = focus_doc.pending_mode.get_untracked().is_some();
                cleanup(move || {
                    laid_out.set(false);
                    if editing_focus.get_untracked() == Some(false) {
                        editing_focus.set(None);
                    }
                });
                let blur_shell = focus_shell.clone();
                let blur_doc = focus_doc.clone();
                let lines_shell = lines_shell.clone();
                let folder_source = folder_source.clone();
                let wrap_shell = wrap_shell.clone();
                let wrap_doc = wrap_doc.clone();
                let wrap_limit_doc = wrap_doc.clone();
                let wrap_limited = computed(move || wrap_limit_doc.source_wrap_limited());
                let map_shell = map_shell.clone();
                let map_source = map_source.clone();
                let map_document = map_document.clone();
                let map_enabled = computed(move || {
                    map_document.editable_body_ready()
                        && map_shell.preference(settings::MINIMAP) == true
                });
                let viewport = signal((0, 0));
                let syntax_doc = source_focus_doc.clone();
                let syntax = computed(move || syntax_doc.source_syntax());
                let find_feedback = finder.clone();
                let find_target = find_doc.clone();
                let find_scroll = finder.clone();
                let scroll_doc = find_doc.clone();
                let find_marks = finder.clone();
                let mark_doc = find_doc.clone();
                let mut classes = nsh_base::editor::EditorClasses::default();
                classes.gutter = Some("pl-[3px] pr-[3px]".into());
                classes.content = Some("pl-[3px]".into());
                classes.line_number = Some("text-(--muted-readable)".into());
                classes.active_line_number = Some("text-(--iris) font-semibold".into());
                classes.active_line = Some("bg-(--paper-active-line)".into());
                let editor = nsh_base::editor::editor()
                    .element_ref(&body)
                    .component_ref(&reference)
                    .anchor_wrap_reflow(true)
                    .preserve_small_han_strokes(true)
                    .viewport_feedback(move || {
                        map_enabled.get() || find_panel::active(&find_feedback, &find_target)
                    })
                    .on_viewport_change(move |range: &nsh_base::editor::EditorRange| {
                        viewport.set((range.start.line, range.end.line));
                        find_panel::source_viewport(&find_scroll, &scroll_doc, *range);
                    })
                    .auto_focus(move || {
                        // An automatic mode change transfers focus explicitly
                        // after verifying that the rich view still owned it.
                        !switching_mode
                            && settings_tab.get() != SettingsTab::Active
                            && source_focus.get() == second
                    })
                    .on_focus(move |_: &()| focus_shell.body_focused(&focus_doc, second, false))
                    .on_blur(move |_: &()| blur_shell.body_blurred(&blur_doc, second, false))
                    .language(move || {
                        Some(SharedString::from(if markdown.get() {
                            "markdown"
                        } else {
                            "plaintext"
                        }))
                    })
                    .highlight_language(move || Some(SharedString::from(syntax.get())))
                    .classes(classes)
                    .decorations(move || {
                        let mut marks = Vec::new();
                        if current_panel.get() == "folder" {
                            if let Some(found) = folder_match
                                .get()
                                .filter(|hit| hit.document == document && hit.second == second)
                            {
                                folder_source.track();
                                if folder_source
                                    .snapshot()
                                    .is_ok_and(|source| source.revision == found.revision)
                                {
                                    let mut mark = nsh_base::editor::EditorDecoration::default();
                                    mark.range = found.range;
                                    mark.class = Some(
                                        "bg-(--apricot-soft) text-(--warning-fg) underline".into(),
                                    );
                                    marks.push(mark);
                                }
                            }
                        }
                        marks.extend(find_panel::source_marks(&find_marks, &mark_doc));
                        marks
                    })
                    .tab_size(move || Some(tab_shell.tab_size(&tab_doc)))
                    .hard_tabs(false)
                    .soft_wrap(move || {
                        !wrap_limited.get() && wrap_shell.source_wrap_preference(&wrap_doc)
                    })
                    .font_family(move || Some(SharedString::from(font_shell.source_font_family())))
                    .font_size(move || px(size_shell.source_font_size()))
                    .line_height(move || px(height_shell.source_font_size() * 1.5))
                    .line_numbers(move || lines_shell.preference(settings::LINE_NUMBERS) == true)
                    .w_full()
                    .flex_1()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .min_h(px(0.0));
                view()
                    .flex_row()
                    .size_full()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .on_layout(move |_: &Bounds<Points>| laid_out.set(true))
                    .child(editor)
                    .child(when(
                        move || map_enabled.get(),
                        move || minimap::render(map_source.clone(), viewport),
                    ))
            }),
        )
        .child(
            view()
                .absolute()
                .top(px(12.0))
                .left(px(16.0))
                .right(right_inset)
                .z_index(1)
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || status_doc.gate.status.get())
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail),
                ),
        );

    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(metric("paperRadius")))
        .overflow_hidden()
        .child(when(
            move || {
                !zen.get()
                    && (!breadcrumb_shell.compact_menu() || current_panel.get() == "folder")
                    && path.with(Option::is_some)
                    && !show_path.displayed_rich()
            },
            move || {
                let breadcrumb_doc = breadcrumb_doc.clone();
                view()
                    .bg(|| color("paper"))
                    .flex_shrink_0()
                    .child(
                        view()
                            .h(px(29.0))
                            .justify_center()
                            .pl(px(14.0))
                            .pr(right_inset)
                            .border_b(border_width)
                            .border_color(divider)
                            .child(
                                text(move || {
                                    let Some(path) = path.get() else {
                                        return String::new();
                                    };
                                    let mut label = breadcrumb_text(&path, root.get().as_deref());
                                    if current_panel.get() == "folder"
                                        && let Some(hit) = folder_match.get().filter(|hit| {
                                            hit.document == document && hit.second == second
                                        })
                                    {
                                        breadcrumb_doc.source.track();
                                        if breadcrumb_doc
                                            .source
                                            .snapshot()
                                            .is_ok_and(|source| source.revision == hit.revision)
                                        {
                                            label.push_str(&format!(
                                                " · 已定位至第 {} 行",
                                                hit.range.start.line + 1
                                            ));
                                        }
                                    }
                                    label
                                })
                                .text_color(secondary_foreground)
                                .text_size(px(font_size("meta")))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Middle),
                            ),
                    )
                    .child(view().h(px(12.0)))
            },
        ))
        .child(content)
        .child(find_panel::overlay(s.clone(), doc.clone()))
        .child(text_transform_panel::overlay(s.clone(), second))
        .child(when(
            move || rich_mode.get() && !zen.get(),
            move || {
                format_button(format_shell.clone(), format_doc.clone(), second)
                    .absolute()
                    .top(px(MODE_CONTROLS_TOP))
                    .right(move || px(mode_capsule_width(wide_paper.get()) + 21.0))
                    .z_index(1)
            },
        ))
        .child(when(
            move || !zen.get() && can_show_mode_button(&mode_doc),
            move || {
                mode_button(s.clone(), doc.clone(), second, Some(wide_paper))
                    .absolute()
                    .top(px(MODE_CONTROLS_TOP))
                    .right(px(16.0))
                    .z_index(1)
            },
        ))
}

fn breadcrumb_text(path: &Path, workspace: Option<&Path>) -> String {
    if let Some(workspace) = workspace
        && let (Some(folder), Ok(relative)) = (workspace.file_name(), path.strip_prefix(workspace))
    {
        return std::iter::once(folder.to_string_lossy())
            .chain(
                relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy()),
            )
            .collect::<Vec<_>>()
            .join(" / ");
    }
    display_path(path)
}

fn restore_editor_scroll(doc: Rc<Document>, rich: bool) {
    if !doc
        .retained_scroll
        .get_untracked()
        .is_some_and(|(mode, _, _)| mode == rich)
    {
        return;
    }
    spawn(async move {
        wait_for_editor_frame(doc.body).await;
        if doc.displayed_rich() == rich {
            session_recovery::apply_scroll(&doc, rich);
        }
    });
}

fn can_show_mode_button(doc: &Document) -> bool {
    doc.editable_body_ready()
        && (doc.is_markdown() || doc.displayed_rich() || doc.pending_mode.get().is_some())
}

const MODE_CONTROLS_TOP: f32 = 12.0;

fn mode_capsule_height() -> f32 {
    metric("modeHeight") + 4.0
}

fn mode_capsule_width(labelled: bool) -> f32 {
    let segment = if labelled { 64.0 } else { metric("modeWidth") };
    segment * 2.0 + 6.0
}

fn mode_button(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    labelled: Option<Memo<bool>>,
) -> View {
    let pending = doc.pending_mode;
    let focus = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    if let Some(labelled) = labelled {
        let material = shell.clone();
        return view()
            .element_ref(&focus)
            .test_id("texzi.editor.mode-toggle")
            .relative()
            .w(move || px(mode_capsule_width(labelled.get())))
            .h(px(mode_capsule_height()))
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .child(local_glass_surface_when(px(9.0), move || {
                material.mode_glass_allowed()
            }))
            .children([true, false].into_iter().map(|rich| {
                let doc = doc.clone();
                let selected = doc.clone();
                let tone = doc.clone();
                let enabled = doc.clone();
                let name = doc.clone();
                let shell = shell.clone();
                icon_button(
                    if rich { FORMAT_ICON } else { SOURCE_ICON },
                    if rich {
                        "切换到富文本"
                    } else {
                        "切换到纯文本"
                    },
                    metric("modeWidth"),
                    15.0,
                )
                .w(move || {
                    px(if labelled.get() {
                        64.0
                    } else {
                        metric("modeWidth")
                    })
                })
                .h(px(metric("modeHeight")))
                .flex_row()
                .gap(px(4.0))
                .border(border_width)
                .border_color(move || {
                    if tone.displayed_rich() == rich {
                        color("iris-border")
                    } else {
                        rgba(0).into()
                    }
                })
                .bg(move || {
                    if selected.displayed_rich() == rich {
                        selected_surface()
                    } else {
                        rgba(0).into()
                    }
                })
                .accessibility_label(move || {
                    Some(SharedString::from(match (rich, name.displayed_rich()) {
                        (true, true) => "富文本模式",
                        (true, false) => "切换到富文本",
                        (false, true) => "切换到纯文本",
                        (false, false) => "纯文本模式",
                    }))
                })
                .selected({
                    let doc = doc.clone();
                    move || doc.displayed_rich() == rich
                })
                .disabled(move || {
                    enabled.pending_mode.get().is_some()
                        || (rich
                            && !enabled.displayed_rich()
                            && enabled.source.disk_len() > large_file::SOURCE_ONLY_BYTES)
                })
                .on_press(move |_: &()| {
                    if doc.displayed_rich() != rich {
                        shell.leave_editor_document(Some(doc.id));
                        shell.second_active.set(second);
                        shell.choose_editor_mode(doc.clone(), rich);
                    }
                })
                .child(when(labelled, move || {
                    text(if rich { "富文本" } else { "纯文本" }).text_size(px(11.0))
                }))
            }));
    }

    let selected = doc.clone();
    let name = doc.clone();
    let disabled = doc.clone();
    let backdrop = doc.clone();
    let label = doc.clone();
    view()
        .element_ref(&focus)
        .test_id("texzi.editor.mode-toggle")
        .relative()
        .w(px(64.0))
        .h(px(metric("modeHeight")))
        .flex_shrink_0()
        .child(
            icon_button(SOURCE_ICON, "切换到纯文本", metric("modeWidth"), 18.0)
                .size_full()
                .flex_row()
                .gap(px(3.0))
                .child(
                    text(move || {
                        if label.displayed_rich() {
                            "纯文本"
                        } else {
                            "富文本"
                        }
                    })
                    .text_size(px(11.0)),
                )
                .bg(move || {
                    selected_surface().opacity(if backdrop.displayed_rich() { 0.0 } else { 0.35 })
                })
                .accessibility_label(move || {
                    Some(SharedString::from(if name.displayed_rich() {
                        "切换到纯文本"
                    } else {
                        "切换到富文本"
                    }))
                })
                .selected(move || !selected.displayed_rich())
                .disabled(move || {
                    disabled.pending_mode.get().is_some()
                        || (!disabled.displayed_rich()
                            && disabled.source.disk_len() > large_file::SOURCE_ONLY_BYTES)
                })
                .on_press(move |_: &()| {
                    shell.leave_editor_document(Some(doc.id));
                    shell.second_active.set(second);
                    shell.choose_editor_mode(doc.clone(), !doc.displayed_rich());
                }),
        )
}

fn format_button(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> View {
    let anchor = element_ref();
    let state = doc.clone();
    let button_focused = Rc::new(Cell::new(false));
    let focused = button_focused.clone();
    let blurred = button_focused.clone();
    view()
        .element_ref(&anchor)
        .role(AccessibilityRole::Button)
        .label("格式命令")
        .accessibility_state(nsh_core::AccessibilityState {
            has_popup: true,
            ..Default::default()
        })
        .items_center()
        .justify_center()
        .app_class(CONTROL_STATES)
        .rounded_full()
        .w(px(metric("modeWidth")))
        .h(px(metric("modeHeight")))
        .border(border_width)
        .border_color(divider)
        .bg(frame)
        .disabled(move || {
            state.pending_mode.get().is_some() || state.gate.busy() || state.controls.open()
        })
        .on_focus(move |_: &()| focused.set(true))
        .on_blur(move |_: &()| blurred.set(false))
        .on_press(move |_: &()| {
            if shell.second_active.get() != second {
                // Native menus preserve their text target. On a group change
                // that target must first become this pane's own editor.
                shell.focus_group(if second { 2 } else { 1 });
            }
            shell.show_format_menu(doc.clone(), second, anchor, button_focused.clone());
        })
        .child(shell_glyph(FORMAT_ICON, 18.0))
}

fn document_paper(
    content: impl IntoElement,
    active: impl Fn() -> bool + 'static,
    zen: Signal<bool>,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .mt(move || px(if zen.get() { 0.0 } else { 4.0 }))
        .pb(move || px(if zen.get() { 46.0 } else { 0.0 }))
        .rounded(move || {
            px(if zen.get() {
                0.0
            } else {
                metric("paperRadius")
            })
        })
        .border(move || if zen.get() { px(0.0) } else { shell_border() })
        .border_color(move || {
            color(if !zen.get() && active() {
                "shell-active-edge"
            } else {
                "shell-edge"
            })
        })
        .bg(|| color("paper"))
        .style_when(
            move || zen.get() && tokens().number("workbench-mica") == Some(1.0),
            |style| {
                style
                    .bg_linear(deg(176.0))
                    .gradient_from(|| color("iris-soft").opacity(0.3))
                    .gradient_to(|| AdaptiveColor::TRANSPARENT)
            },
        )
        .child(content)
}

fn groups(s: Rc<Shell>) -> AnyElement {
    let down = s.split_down.get();
    let zen = s.zen;
    let second_active = s.second_active;
    let primary = s.clone();
    let second = s.clone();
    splitter::groups(
        s,
        down,
        dynamic(move || {
            primary.primary().map(|doc| {
                let content = if let Some(large) = &doc.large {
                    large_file::viewer(primary.clone(), doc.clone(), large.clone()).into_element()
                } else {
                    editor(primary.clone(), doc, false).into_element()
                };
                document_paper(content, move || !second_active.get(), zen)
            })
        }),
        move || {
            let second = second.clone();
            dynamic(move || {
                second.split.get().map(|doc| {
                    document_paper(
                        editor(second.clone(), doc, true),
                        move || second_active.get(),
                        zen,
                    )
                })
            })
        },
    )
}

pub(crate) fn view_shell(startup: &StartupMode) -> impl IntoElement {
    let shell = Shell::new();
    if let Err(error) = session_recovery::start(&shell, startup) {
        shell.notice.set(format!("无法启用会话恢复 · {error}"));
    }
    if let StartupMode::Explicit(request) = startup {
        shell.open_launch_request(request);
    }
    provide_context(crate::origami::VisualPreferences::watch(
        shell.draft_dialog_host,
    ));
    render_shell(shell)
}

fn title_bar(
    shell: Rc<Shell>,
    quick_trigger: Signal<Option<Bounds<Points>>>,
    menu_bounds: Signal<Option<Bounds<Points>>>,
) -> impl IntoElement {
    let focus_scope = shell.goto_line.chrome_focus();
    let window = shell.window.clone();
    let search = shell.clone();
    let width = shell.clone();
    let keycap_width = shell.clone();
    let offset = shell.clone();
    let compact = shell.clone();
    let trigger = shell.clone();
    let menus = shell.clone();
    let preferences = shell.settings.clone();
    let panel = shell.panel;
    let query = shell.palette_query;
    let compact_menus = computed(move || shell.compact_menu());
    view()
        .element_ref(&focus_scope)
        .flex_row()
        .items_center()
        .h(px(metric("title")))
        .flex_shrink_0()
        .pr(move || window.title_bar().right)
        .border_b(shell_border)
        .border_color(shell_divider)
        .window_drag(true)
        .child(title_icon(preferences))
        .child(dynamic(move || {
            let mut row = view()
                .flex_row()
                .flex_shrink_0()
                .on_layout(move |bounds: &Bounds<Points>| menu_bounds.set(Some(*bounds)))
                .role(AccessibilityRole::Menubar);
            if compact_menus.get() {
                row = row.child(title_menu::anchored(menus.clone(), None));
            } else {
                for group in MenuGroup::ALL {
                    row = row.child(title_menu::anchored(menus.clone(), Some(group)));
                }
            }
            row
        }))
        .child(
            view()
                .w(move || width.title_search_width())
                .min_w(px(0.0))
                .ml(move || px(offset.title_search_left() - offset.title_menu_end()))
                .h(move || {
                    px(if trigger.compact_menu() {
                        metric("menuHit")
                    } else {
                        27.0
                    })
                })
                .on_layout(move |bounds: &Bounds<Points>| quick_trigger.set(Some(*bounds)))
                .window_drag(false)
                .child(
                    view()
                        .size_full()
                        .px(px(8.0))
                        .flex_row()
                        .gap(px(6.0))
                        .items_center()
                        .overflow_hidden()
                        .app_class(CONTROL_STATES)
                        .rounded(px(8.0))
                        .border(shell_border)
                        .border_color(shell_divider)
                        .bg(move || {
                            if is_quick_panel(&panel.get()) {
                                color("iris-soft")
                            } else {
                                color("paper").opacity(0.52)
                            }
                        })
                        .focusable(true)
                        .role(AccessibilityRole::Button)
                        .label(SPOTLIGHT_LABEL)
                        .child(
                            view()
                                .text_color(|| color("iris"))
                                .child(shell_glyph(SEARCH_ICON, 14.0)),
                        )
                        .child(when(
                            move || !compact.compact_menu(),
                            move || {
                                text(move || {
                                    if is_quick_panel(&panel.get()) && !query.with(String::is_empty)
                                    {
                                        query.get()
                                    } else {
                                        "搜索文件、命令或设置…".to_owned()
                                    }
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail)
                                .text_color(secondary_foreground)
                                .text_size(px(font_size("meta")))
                            },
                        ))
                        .child(when(
                            move || keycap_width.title_search_width().0 >= 240.0,
                            || {
                                shortcut_cap("Ctrl+K")
                                    .border(shell_border)
                                    .border_color(shell_divider)
                            },
                        ))
                        .on_press(move |_: &()| {
                            if is_quick_panel(&search.panel.get()) {
                                search.close_panel();
                            } else {
                                search.run("texzi.navigation.spotlight");
                            }
                        }),
                ),
        )
        .child(view().flex_1().min_w(px(TITLE_DRAG_MIN)).h_full())
}

fn title_icon(preferences: Rc<settings::Settings>) -> impl IntoElement {
    view()
        .w(px(TITLE_ICON_WIDTH))
        .items_center()
        .justify_center()
        .child(
            image(move || crate::palette_icons::badge(preferences.palette()))
                .w(px(20.0))
                .h(px(20.0))
                .accessible(false),
        )
}

fn activity_bar(s: Rc<Shell>) -> impl IntoElement {
    let files = s.clone();
    let search = s.clone();
    let toolbox = s.clone();
    let toolbox_selection = s.clone();
    let settings = s.clone();
    let settings_selected = s.settings_tab;
    view()
        .element_ref(&s.goto_line.chrome_focus())
        .w(px(metric("rail")))
        .flex_shrink_0()
        .items_center()
        .pt(px(3.0))
        .pb(px(4.0))
        .child(activity_icon(
            FILES_ICON,
            "资源管理器",
            34.0,
            {
                let s = s.clone();
                move || {
                    !s.settings_active()
                        && s.drawer().get()
                        && s.panel.get() != "folder"
                        && !s.toolbox_visible()
                }
            },
            move || files.toggle_files(),
        ))
        .child(dynamic(move || {
            let label = if s.root.with(Option::is_some) {
                "在文件夹中搜索"
            } else {
                "当前文件搜索"
            };
            let panel = s.panel;
            let search = search.clone();
            activity_icon(
                SEARCH_ICON,
                label,
                34.0,
                move || panel.get() == "folder",
                move || search.run("texzi.find.inFolder"),
            )
        }))
        .child(activity_icon(
            TOOLBOX_ICON,
            "文字工具箱",
            32.0,
            move || toolbox_selection.toolbox_visible(),
            move || toolbox.toggle_toolbox(),
        ))
        .child(view().flex_1().min_h(px(0.0)))
        .child(activity_icon(
            SETTINGS_ICON,
            "设置",
            34.0,
            move || settings_selected.get() == SettingsTab::Active,
            move || settings.show_settings(),
        ))
}

fn activity_icon(
    path: &'static str,
    label: &'static str,
    target_size: f32,
    selected: impl Fn() -> bool + Clone + 'static,
    activate: impl Fn() + 'static,
) -> impl IntoElement {
    let surface = selected.clone();
    let ink = selected.clone();
    view()
        .relative()
        .w(px(metric("rail")))
        .h(px(metric("rail")))
        .items_center()
        .justify_center()
        .child(
            icon_button(path, label, target_size, metric("railIcon"))
                .bg(move || {
                    if surface() {
                        selected_surface()
                    } else {
                        rgba(0).into()
                    }
                })
                .text_color(move || {
                    color(if ink() {
                        "selected-text"
                    } else {
                        "muted-readable"
                    })
                })
                .selected(selected.clone())
                .on_press(move |_: &()| activate()),
        )
        .child(when(selected, || {
            view()
                .absolute()
                .left(px(0.0))
                .top(px(8.0))
                .bottom(px(8.0))
                .w(px(3.0))
                .rounded(px(2.0))
                .bg(indicator)
        }))
}

const FOLDER_ICON: &str = "M3 6h7l2 3h9v10H3z";
const SPLIT_ICON: &str = "M3 5h18v14H3zM12 5v14";
const FILES_ICON: &str = "M7 5V3h8l4 4v12h-2M15 3v5h4M5 7h10v14H5z";
const SEARCH_ICON: &str = "M15.5 15.5L21 21M17.5 10.5a7 7 0 1 1-14 0 7 7 0 0 1 14 0";
const TOOLBOX_ICON: &str = "M3 8h18v12H3zM8 8V4h8v4M3 13h18M10 12v3h4v-3";
const SETTINGS_ICON: &str = "M10 3h4l.5 2.5 2 .9 2.2-1.3 2.2 2.2-1.3 2.2.9 2L23 12l-2.5.5-.9 2 1.3 2.2-2.2 2.2-2.2-1.3-2 .9L14 21h-4l-.5-2.5-2-.9-2.2 1.3-2.2-2.2 1.3-2.2-.9-2L1 12l2.5-.5.9-2-1.3-2.2 2.2-2.2 2.2 1.3 2-.9L10 3zM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0";
const CLOSE_ICON: &str = "M6 6l12 12M18 6L6 18";
const FORMAT_ICON: &str = "M3 18l5-12 5 12M5 14h6M16 8h5M16 12h5M16 16h5";
const SOURCE_ICON: &str = "M4 6l6 5-6 5M12 17h8";
const ADD_ICON: &str = "M5 12h14M12 5v14";
const CHEVRON_DOWN_ICON: &str = "M6 10l6 6 6-6";

fn shell_glyph(path: &str, size: f32) -> impl IntoElement {
    let source = ImageSrc::svg_markup(&format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{path}" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
    ));
    svg(source).w(px(size)).h(px(size)).flex_shrink_0()
}

fn shortcut_cap(label: impl Into<SharedString>) -> View {
    view()
        .h(px(18.0))
        .px(px(5.0))
        .flex_shrink_0()
        .justify_center()
        .rounded(px(4.0))
        .border(border_width)
        .border_color(divider)
        .bg(|| color("paper-subtle"))
        .child(
            text(label.into())
                .text_size(px(10.5))
                .text_color(secondary_foreground)
                .number_of_lines(1),
        )
}

fn icon_button(
    path: &str,
    label: &'static str,
    target: f32,
    glyph: f32,
) -> nsh_base::ButtonElement {
    nsh_base::button()
        .w(px(target))
        .h(px(target))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .app_class(CONTROL_STATES)
        .rounded(px(6.0))
        .accessibility_label(label)
        .child(shell_glyph(path, glyph))
}

fn file_sidebar(s: Rc<Shell>, compact: bool) -> impl IntoElement {
    let close = s.clone();
    let header = s.clone();
    let panel = s.panel;
    // An editor overlay can change `panel` without changing the sidebar.
    // Keep a visible toolbox mounted so its initial focus never replaces it.
    let folder_search = computed(move || panel.get() == "folder");
    let width = s.sidebar_width;
    let start = s.sidebar_drag_start;
    let window = s.window.clone();
    let max_width = move || {
        window.state().map_or(560.0, |state| {
            let reserve = if compact { 28.0 } else { 244.0 };
            (state.content_bounds.size.width.0 - reserve).clamp(160.0, 560.0)
        })
    };
    let layout_max = max_width.clone();
    let visible_width = move || width.get().min(layout_max());
    let drag_start_width = visible_width.clone();
    view()
        .element_ref(&s.goto_line.chrome_focus())
        .relative()
        .style_when(
            move || compact,
            |style| {
                style
                    .absolute()
                    .left_0()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .z_index(2)
            },
        )
        .w(move || px(visible_width()))
        .max_w(relative(1.0))
        .flex_shrink_0()
        .bg(move || {
            color(if compact {
                "glass-solid"
            } else {
                "mica-sidebar"
            })
        })
        .border_r(shell_border)
        .border_color(shell_divider)
        .child(when(
            move || !folder_search.get(),
            move || {
                let header = header.clone();
                let close = close.clone();
                view()
                    .h(px(33.0))
                    .px(px(16.0))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || {
                            if header.toolbox_visible() {
                                "文字工具箱"
                            } else {
                                "资源管理器"
                            }
                        })
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("ink-2"))
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(dynamic(move || {
                        let close = close.clone();
                        let toolbox = close.toolbox_visible();
                        (compact || toolbox).then(|| {
                            let label = if toolbox {
                                "关闭文字工具箱"
                            } else {
                                "关闭资源管理器"
                            };
                            icon_button(CLOSE_ICON, label, 24.0, 12.0).on_press(move |_: &()| {
                                if toolbox {
                                    close.dismiss_toolbox();
                                } else {
                                    close.compact_drawer.set(false);
                                    close.restore_editor_focus();
                                }
                            })
                        })
                    }))
            },
        ))
        .child(dynamic(move || {
            if folder_search.get() {
                folder_search_panel(s.clone()).into_element()
            } else if s.toolbox_visible() {
                toolbox::panel(s.clone())
            } else {
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .px(px(8.0))
                    .pb(px(8.0))
                    .child(folder(s.clone()))
                    .into_element()
            }
        }))
        .child(
            nsh_base::resize_handle()
                .edge(nsh_base::HandleEdge::Trailing)
                .accessibility_label("调整资源管理器宽度")
                .on_drag_start(move || start.set(drag_start_width()))
                .on_drag_move(move |offset: &Points| {
                    width.set((start.get_untracked() + offset.0).clamp(160.0, max_width()));
                }),
        )
}

const TAB_CLOSE_GROUP: &str = "workbench-tab";

fn tab_close_button(
    shell: Rc<Shell>,
    label: &'static str,
    active: impl Fn() -> bool + 'static,
    close: impl Fn() + 'static,
) -> impl IntoElement {
    let active_shell = shell.clone();
    icon_button(CLOSE_ICON, label, 24.0, 12.0)
        .text_color(|| color("muted-readable"))
        .style_when(
            move || active_shell.preference(settings::TAB_CLOSE) == "active" && !active(),
            |style| style.invisible(),
        )
        .style_when(
            move || shell.preference(settings::TAB_CLOSE) == "hover",
            |style| style.opacity(0.0),
        )
        .group_hover_named(TAB_CLOSE_GROUP, |style| style.opacity(1.0))
        .group_focus_within_named(TAB_CLOSE_GROUP, |style| style.opacity(1.0))
        .on_press(move |_: &()| close())
}

fn tab_ribbon() -> impl IntoElement {
    crate::origami::ribbon(
        view()
            .absolute()
            .bottom(px(0.0))
            .left(px(10.0))
            .right(px(10.0))
            .h(px(metric("tabMark")))
            .rounded_full()
            .pointer_events(PointerEvents::None),
    )
}

fn settings_tab_button(shell: Rc<Shell>) -> impl IntoElement {
    let settings_tab = shell.settings_tab;
    let open = shell.clone();
    let close = shell.clone();
    view()
        .relative()
        .group_named(TAB_CLOSE_GROUP)
        .h(px(metric("tab")))
        .rounded(px(metric("tabRadius")))
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .pr(px(6.0))
        .bg(move || {
            if settings_tab.get() == SettingsTab::Active {
                current_color("tab-active-bg")
            } else {
                Hsla::from(rgba(0))
            }
        })
        .child(
            nsh_base::button()
                .h_full()
                .px(px(10.0))
                .gap(px(5.0))
                .flex_row()
                .items_center()
                .app_class(CONTROL_STATES)
                .text_color(move || {
                    color(if settings_tab.get() == SettingsTab::Active {
                        "selected-text"
                    } else {
                        "ink-1"
                    })
                })
                .accessibility_label("设置标签")
                .selected(move || settings_tab.get() == SettingsTab::Active)
                .on_press(move |_: &()| open.show_settings())
                .child(shell_glyph(SETTINGS_ICON, 14.0))
                .child(text("设置").text_size(px(font_size("label")))),
        )
        .child(tab_close_button(
            shell,
            "关闭设置标签",
            move || settings_tab.get() == SettingsTab::Active,
            move || close.dismiss_settings(true),
        ))
        .child(when(
            move || settings_tab.get() == SettingsTab::Active,
            tab_ribbon,
        ))
}

fn document_tab(s: Rc<Shell>, tab_document: ReadSignal<Rc<Document>>) -> impl IntoElement {
    let tab_name_shell = s.clone();
    let active = s.active;
    let settings_tab = s.settings_tab;
    let tab = s.clone();
    let close = s.clone();
    let id = tab_document.get_untracked().id;
    view()
        .relative()
        .group_named(TAB_CLOSE_GROUP)
        .h(px(metric("tab")))
        .rounded(px(metric("tabRadius")))
        .border(shell_border)
        .border_color(move || {
            if active.get() == id && settings_tab.get() != SettingsTab::Active {
                shell_divider()
            } else {
                rgba(0).into()
            }
        })
        .min_w(px(104.0))
        .max_w(px(metric("tabLimit")))
        .pr(px(6.0))
        .flex_row()
        .items_center()
        .bg(move || {
            if active.get() == id && settings_tab.get() != SettingsTab::Active {
                current_color("tab-active-bg")
            } else {
                Hsla::from(rgba(0))
            }
        })
        .child(
            nsh_base::button()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .app_class(CONTROL_STATES)
                .text_color(move || {
                    color(
                        if active.get() == id && settings_tab.get() != SettingsTab::Active {
                            "selected-text"
                        } else {
                            "ink-1"
                        },
                    )
                })
                .accessibility_label(move || {
                    Some(SharedString::from(tab_document.with(|document| {
                        save_status::tab_accessibility_label(&tab_name_shell, document)
                    })))
                })
                .selected(move || active.get() == id && settings_tab.get() != SettingsTab::Active)
                .child(dynamic(move || {
                    let current = tab_document.get();
                    if current.large.is_some() || current.source.disk_len() >= LARGE_BYTES {
                        Some(large_file_chip("大文件".into()).into_element())
                    } else {
                        current.path.with(|path| {
                            path.as_deref()
                                .and_then(file_kind)
                                .map(|kind| file_type_chip(kind).into_element())
                        })
                    }
                }))
                .child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .overflow_hidden()
                        .child(
                            text(move || tab_document.with(|document| document.name()))
                                .text_size(px(font_size("label")))
                                .whitespace_nowrap()
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Middle),
                        ),
                )
                .child(when(
                    move || tab_document.with(|doc| save_status::is_dirty(doc)),
                    || {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .flex_shrink_0()
                            .app_class("rounded-full")
                            .bg(|| color("apricot"))
                    },
                ))
                .on_press(move |_: &()| {
                    let from_settings = tab.settings_active();
                    tab.activate_primary(id);
                    if from_settings {
                        tab.restore_editor_focus();
                    }
                }),
        )
        .child(tab_close_button(
            close.clone(),
            "关闭此标签",
            move || active.get() == id && settings_tab.get() != SettingsTab::Active,
            move || close.close_tab(id),
        ))
        .child(when(
            move || active.get() == id && settings_tab.get() != SettingsTab::Active,
            tab_ribbon,
        ))
}

fn tab_bar(s: Rc<Shell>) -> impl IntoElement {
    let docs = s.docs;
    let active = s.active;
    let settings_tab = s.settings_tab;
    let preferences_tab = s.clone();
    let new_tab = s.clone();
    let split = s.split;
    let split_tab = s.clone();
    view()
        .element_ref(&s.goto_line.chrome_focus())
        .h(px(metric("tabTrack")))
        .flex_shrink_0()
        .items_center()
        .flex_row()
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .h(px(metric("tabTrack")))
                        .gap(px(4.0))
                        .pl(px(metric("splitGap")))
                        .child(each(
                            move || docs.get(),
                            |doc: &Rc<Document>| doc.id,
                            move |doc, _| {
                                let id = doc.get_untracked().id;
                                let display = computed(move || {
                                    split_tabs::placement(
                                        id,
                                        active.get(),
                                        split.with(|doc| doc.as_ref().map(|doc| doc.id)),
                                    )
                                });
                                let shell = s.clone();
                                dynamic(move || match display.get() {
                                    split_tabs::Placement::Single => {
                                        Some(document_tab(shell.clone(), doc).into_element())
                                    }
                                    split_tabs::Placement::Combined => split.get().map(|second| {
                                        split_tabs::render(shell.clone(), doc.get(), second)
                                            .into_element()
                                    }),
                                    split_tabs::Placement::RepresentedInCombined => None,
                                })
                            },
                        ))
                        .child(when(
                            move || settings_tab.get() != SettingsTab::Closed,
                            move || settings_tab_button(preferences_tab.clone()),
                        )),
                ),
        )
        .child(
            icon_button(ADD_ICON, "新建标签", 32.0, 16.0)
                .ml(px(4.0))
                .on_press(move |_: &()| new_tab.run("texzi.file.new")),
        )
        .child(
            icon_button(SPLIT_ICON, "向右拆分编辑组", 32.0, 16.0)
                .mr(px(4.0))
                .disabled(move || split.get().is_some())
                .on_press(move |_: &()| split_tab.run("texzi.group.splitRight")),
        )
}

fn render_shell(s: Rc<Shell>) -> impl IntoElement {
    let preferences = s.settings.clone();
    crate::origami::install(move || preferences.palette());
    let toolbar = s.clone();
    let tabs = s.clone();
    let side = s.clone();
    let compact_side = s.clone();
    let activity = s.clone();
    let show_activity = s.clone();
    let content = s.clone();
    let settings_side = s.clone();
    let preferences_side = s.clone();
    let preferences_page = s.clone();
    let settings_tab = s.settings_tab;
    let narrow = signal(false);
    let stack_settings_categories = signal(false);
    let settings_size = signal(None::<Size<Points>>);
    let editor_width = signal(None::<Points>);
    let layout = s.clone();
    let compact_menus = stored(layout.compact_menu());
    effect(move || {
        let width = layout.content_width();
        let compact = layout.compact_menu();
        if (compact_menus.replace(compact) != compact || layout.zen.get())
            && (layout.open_title_menu.get_untracked().is_some()
                || layout.title_menu_target.get_untracked().is_some())
        {
            title_menu::dismiss(&layout);
        }
        if settings_tab.get() == SettingsTab::Active {
            let stacked = width < metric("settingsStackBelow");
            stack_settings_categories.set(stacked);
            let categories = if stacked { 0.0 } else { metric("sidebar") };
            narrow.set(width - categories - metric("rail") < metric("settingsStackBelow"));
        }
    });
    let panels = s.clone();
    let quick = s.clone();
    let status_shell = s.clone();
    let zen_footer = s.clone();
    let drop_shell = s.clone();
    let tab_focus = s.clone();
    let zen = s.zen;
    let zen_armed = s.zen_exit.armed;
    let zen_notice = s.notice;
    let nav_panel = s.panel;
    let workbench_focused = signal(false);
    let quick_trigger = signal(None::<Bounds<Points>>);
    let menu_bounds = signal(None::<Bounds<Points>>);
    s.draft_dialog_host
        .on_focus_in(move || workbench_focused.set(true));
    s.draft_dialog_host
        .on_focus_out(move || workbench_focused.set(false));
    crate::origami::mica_shell(view())
        .element_ref(&s.draft_dialog_host)
        .relative()
        .size_full()
        .text_color(|| color("ink-1"))
        .text_size(px(font_size("bodyUI")))
        .style_when(move || zen.get(), |style| style.bg(|| color("paper")))
        .on_file_drop(move |event: &FileDropEvent| drop_shell.open_dropped(&event.uris))
        .on_key_down(move |event: &KeyEvent| {
            if event.key.as_ref() == "Tab" {
                tab_focus.goto_line.advance_focus();
            }
        })
        .child(when(
            move || !zen.get(),
            move || title_bar(toolbar.clone(), quick_trigger, menu_bounds),
        ))
        .child(
            view()
                .relative()
                .flex_row()
                .flex_1()
                .child(when(
                    move || !zen.get() && !show_activity.compact_menu(),
                    move || activity_bar(activity.clone()),
                ))
                .child(when(
                    {
                        let s = side.clone();
                        move || {
                            !s.compact_menu()
                                && (nav_panel.get() == "folder"
                                    || s.toolbox_visible()
                                    || (s.sidebar.get() && !zen.get() && !s.settings_active()))
                        }
                    },
                    move || file_sidebar(side.clone(), false),
                ))
                .child(when(
                    move || {
                        !zen.get()
                            && nav_panel.get() != "folder"
                            && settings_tab.get() == SettingsTab::Active
                            && settings_side.content_width() >= metric("settingsStackBelow")
                    },
                    move || settings_view::sidebar(preferences_side.settings_view.clone(), false),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(when(move || !zen.get(), move || tab_bar(tabs.clone())))
                        .child(
                            view()
                                .relative()
                                .flex_1()
                                .min_h(px(0.0))
                                .child(
                                    view()
                                        .size_full()
                                        .w(move || {
                                            if settings_tab.get() == SettingsTab::Active {
                                                editor_width
                                                    .get()
                                                    .map(Length::from)
                                                    .unwrap_or_else(|| relative(1.0).into())
                                            } else {
                                                relative(1.0).into()
                                            }
                                        })
                                        .on_layout(move |bounds: &Bounds<Points>| {
                                            if settings_tab.get_untracked() != SettingsTab::Active {
                                                editor_width.set(Some(bounds.size.width));
                                            }
                                        })
                                        .style_when(
                                            move || settings_tab.get() == SettingsTab::Active,
                                            |style| style.invisible(),
                                        )
                                        .child(dynamic(move || groups(content.clone()))),
                                )
                                // Keep the native scroller alive until the settings tab closes.
                                .child(when(
                                    move || settings_tab.get() != SettingsTab::Closed,
                                    move || {
                                        let categories = preferences_page.settings_view.clone();
                                        // The document layout has different sidebars. Keep the last
                                        // settings viewport while hidden so it cannot clamp the scroll.
                                        let retained_size = move || {
                                            (settings_tab.get() == SettingsTab::Inactive)
                                                .then(|| settings_size.get())
                                                .flatten()
                                        };
                                        view()
                                            .absolute()
                                            .top(px(metric("splitGap")))
                                            .left(px(metric("splitGap")))
                                            .right(px(metric("splitGap")))
                                            .bottom(px(metric("splitGap")))
                                            .w(move || {
                                                retained_size()
                                                    .map_or(Length::from(auto()), |size| {
                                                        size.width.into()
                                                    })
                                            })
                                            .h(move || {
                                                retained_size()
                                                    .map_or(Length::from(auto()), |size| {
                                                        size.height.into()
                                                    })
                                            })
                                            .on_layout(move |bounds: &Bounds<Points>| {
                                                if settings_tab.get_untracked()
                                                    == SettingsTab::Active
                                                {
                                                    settings_size.set(Some(bounds.size));
                                                }
                                            })
                                            .min_h(px(0.0))
                                            .rounded(px(metric("paperRadius")))
                                            .style_when(
                                                move || settings_tab.get() != SettingsTab::Active,
                                                |style| style.invisible(),
                                            )
                                            .border(shell_border)
                                            .border_color(shell_divider)
                                            .bg(|| color("paper"))
                                            .overflow_hidden()
                                            .child(when(stack_settings_categories, move || {
                                                settings_view::sidebar(categories.clone(), true)
                                            }))
                                            .child(settings_view::content(
                                                preferences_page.settings.clone(),
                                                preferences_page.settings_view.clone(),
                                                preferences_page.root,
                                                narrow,
                                            ))
                                    },
                                )),
                        )
                        .child(dynamic(move || {
                            (!is_quick_panel(&panels.panel.get()))
                                .then(|| panel(panels.clone()))
                                .flatten()
                        })),
                )
                .child(when(
                    {
                        let shell = compact_side.clone();
                        move || {
                            shell.compact_menu()
                                && (nav_panel.get() == "folder"
                                    || shell.toolbox_visible()
                                    || (shell.compact_drawer.get()
                                        && !zen.get()
                                        && !shell.settings_active()))
                        }
                    },
                    move || file_sidebar(compact_side.clone(), true),
                )),
        )
        .child(when(
            move || !zen.get(),
            move || status_bar(status_shell.clone()),
        ))
        .child(when(
            move || zen.get(),
            move || zen_count::footer(zen_footer.clone()),
        ))
        .child(when(
            move || zen.get() && (zen_armed.get() || zen_notice.with(|s| s == NO_PAGED_PREVIEW)),
            move || {
                view()
                    .absolute()
                    .top(px(51.0))
                    .left_0()
                    .right_0()
                    .z_index(2)
                    .flex_row()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        view()
                            .relative()
                            .min_w(px(0.0))
                            .test_id("texzi.zen.exit-hint")
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .px(|| px(13.0 + border_width().0))
                            .py(|| px(6.0 + border_width().0))
                            .child(local_glass_surface(px(16.0)))
                            .child(
                                text("专注写作")
                                    .text_size(px(font_size("meta")))
                                    .text_color(|| color("iris")),
                            )
                            .child(when(move || zen_armed.get(), || shortcut_cap("Esc")))
                            .child(
                                text(move || {
                                    if zen_armed.get() {
                                        fullscreen_zen::ESC_HINT
                                    } else {
                                        NO_PAGED_PREVIEW
                                    }
                                })
                                .text_size(px(font_size("label")))
                                .number_of_lines(1),
                            )
                            .child(crate::origami::ribbon(
                                view()
                                    .absolute()
                                    .bottom_0()
                                    .left(relative(0.16))
                                    .right(relative(0.16))
                                    .h(px(metric("tabMark")))
                                    .rounded_full(),
                            )),
                    )
            },
        ))
        .child(dynamic(move || {
            let mode = quick.panel.get();
            if !is_quick_panel(&mode) {
                return None;
            }
            let width = quick.clone();
            let position = quick.clone();
            let outside = quick.clone();
            Some(
                overlay()
                    .absolute()
                    .top(px(metric("spotTop")))
                    .left(move || {
                        px((position.content_width() - position.quick_panel_width().0) / 2.0)
                    })
                    .w(move || width.quick_panel_width())
                    .z_index(3)
                    .window_drag(false)
                    .on_press_outside(move |point: &Point<Points>| {
                        // The toolbar commands handle their own dismissal on release.
                        let title_command = !zen.get()
                            && [quick_trigger, menu_bounds].into_iter().any(|bounds| {
                                bounds
                                    .with(|frame| frame.is_some_and(|frame| frame.contains(point)))
                            });
                        if !title_command {
                            outside.close_quick_on_press_outside(workbench_focused);
                        }
                    })
                    .child(quick_panel(quick.clone(), &mode))
                    .into_element(),
            )
        }))
}

const LARGE_SOURCE_NO_HIGHLIGHT: &str = "大文件 · 无高亮";
const LARGE_SOURCE_NO_WRAP: &str = "已暂停自动换行";
const LARGE_IMPORT_COMPLETE: &str = "大文件加载完成 · 可编辑";
const SAME_DOCUMENT_SPLIT_NOTICE: &str = "同一文档已拆分为两个独立视图，共享正文与撤销历史";
const STATUS_INSET: f32 = 12.0;

fn workbench_status(document: &Shell) -> (String, &'static str) {
    let mut message = document.notice.get();
    let current = document.current();
    if message == text_transform_panel::UNDO_NOTICE
        && !current.as_ref().is_some_and(|doc| {
            document
                .text_transform
                .undo_notice_matches(doc, document.second_active.get())
        })
    {
        message.clear();
    }
    let import_complete = message.is_empty()
        && current
            .as_ref()
            .is_some_and(|doc| doc.import_complete.get());
    if import_complete {
        message = LARGE_IMPORT_COMPLETE.to_owned();
    }
    let large = current.as_ref().and_then(|doc| doc.large.as_ref());
    let important = |message: &str| {
        ["失败", "未能", "无法", "错误"]
            .iter()
            .any(|part| message.contains(part))
    };
    let tone = if important(&message) {
        "error-fg"
    } else if large.is_some() {
        "warning-fg"
    } else {
        "muted-readable"
    };
    let message = if let Some(large) = large {
        let archived = current.as_ref().is_some_and(|doc| {
            session_recovery::archive_location(document, doc.id).is_some_and(|location| {
                matches!(location.state, session_recovery::ArchiveState::Written)
                    && doc
                        .path
                        .with(|path| location.matches_original(path.as_deref()))
            })
        });
        let state = if archived {
            format!("{} · 草稿已归档", large.status())
        } else {
            large.status()
        };
        if message.is_empty() {
            state
        } else if important(&message) {
            format!("{message} · {state}")
        } else {
            format!("{state} · {message}")
        }
    } else {
        message
    };
    if large.is_none()
        && message.is_empty()
        && let Some(scope) = find_panel::status_scope(document)
    {
        return (scope, "muted-readable");
    }
    if let Some(doc) = current
        .as_ref()
        .filter(|doc| doc.large.is_none() && !doc.displayed_rich())
    {
        let hints = if doc.source_wrap_limited() {
            document
                .compact_menu()
                .then(|| format!("{LARGE_SOURCE_NO_HIGHLIGHT} · {LARGE_SOURCE_NO_WRAP}"))
        } else if doc.source_editor_laid_out.get() {
            doc.reference
                .api::<EditorApi>()
                .and_then(|editor| editor.first_highlight_limit_line())
                .map(|_| "长行 · 局部无高亮".to_owned())
        } else {
            None
        };
        if let Some(hints) = hints {
            return if important(&message) {
                (format!("{message} · {hints}"), tone)
            } else if import_complete {
                (format!("{hints} · {LARGE_IMPORT_COMPLETE}"), "warning-fg")
            } else {
                (hints, "warning-fg")
            };
        }
    }
    if message.is_empty()
        && let Some(hint) = current
            .as_ref()
            .filter(|doc| doc.displayed_rich())
            .and_then(|doc| doc.gate.current_link_hint())
    {
        return (hint, "muted-readable");
    }
    (message, tone)
}

fn status_bar(shell: Rc<Shell>) -> impl IntoElement {
    let document = shell.clone();
    let status = computed(move || workbench_status(&document));
    let layout = shell.clone();
    let message_layout = shell.clone();
    view()
        .element_ref(&shell.goto_line.chrome_focus())
        .h(px(metric("status")))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(move || px(if layout.compact_menu() { 4.0 } else { 8.0 }))
        .px(px(STATUS_INSET))
        .bg(|| color("mica-statusbar"))
        .border_t(shell_border)
        .border_color(shell_divider)
        .text_color(secondary_foreground)
        .text_size(px(font_size("meta")))
        .tabular_nums()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(move || {
                    px(if message_layout.compact_menu() {
                        4.0
                    } else {
                        8.0
                    })
                })
                .child(save_status::primary(shell.clone()))
                .child(save_status::secondary(shell.clone()))
                .child(dynamic(move || {
                    let (message, tone) = status.get();
                    (!message.is_empty()).then(|| {
                        text(message.clone())
                            .accessible(true)
                            .label(message)
                            .text_color(move || color(tone))
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                    })
                })),
        )
        .child(dynamic(move || {
            let doc = shell.selected_document()?;
            let compact = shell.compact_menu();
            if doc.large.is_some() {
                return None;
            }
            let rich = doc.displayed_rich();
            let position = if rich {
                doc.gate.rich_cursor_feedback()
            } else {
                doc.source.cursor_feedback(None)
            };
            let (encoding, newline) = doc.source.file_status()?;
            let mut fields = view()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(if compact { 4.0 } else { 12.0 }));
            if let Some(position) = position {
                fields = fields.child(goto_line::status_button(shell.clone(), position));
            }
            if !rich && !compact {
                let anchor = element_ref();
                let activate = shell.clone();
                let label_shell = shell.clone();
                let label_doc = doc.clone();
                let resize_doc = doc.clone();
                if doc.source_wrap_limited() {
                    fields = fields.child(text(LARGE_SOURCE_NO_HIGHLIGHT).number_of_lines(1));
                    fields = fields.child(text(LARGE_SOURCE_NO_WRAP).number_of_lines(1));
                }
                fields = fields.child(
                    center_action(nsh_base::button())
                        .element_ref(&anchor)
                        .accessibility_label("当前文档缩进宽度")
                        .disabled(shell.settings_active())
                        .child(
                            text(move || format!("空格：{}", label_shell.tab_size(&label_doc)))
                                .number_of_lines(1),
                        )
                        .on_press(move |_: &()| {
                            activate.show_tab_size_menu(resize_doc.clone(), anchor)
                        }),
                );
            }
            let ending = line_endings::status_button(shell.clone(), newline);
            let language = language_picker::status_button(shell.clone(), doc);
            if !compact {
                fields = fields.child(text(encoding).number_of_lines(1));
            }
            Some(fields.child(ending).child(language).into_element())
        }))
}

fn is_quick_panel(mode: &str) -> bool {
    quick_lists_files(mode) || mode == "commands"
}

fn quick_lists_files(mode: &str) -> bool {
    matches!(mode, "files" | "spotlight")
}

#[derive(Clone, Copy)]
struct FileKind {
    label: &'static str,
    foreground: &'static str,
    surface: &'static str,
}

fn file_kind(path: &Path) -> Option<FileKind> {
    if let Some(kind) = source_highlight::identify(path) {
        let (foreground, surface) = if kind.badge == "MD" {
            ("selected-text", "selected-bg")
        } else {
            ("warning-fg", "apricot-soft")
        };
        return Some(FileKind {
            label: kind.badge,
            foreground,
            surface,
        });
    }
    let extension = path.extension()?.to_str()?;
    let (label, foreground, surface) = match extension.to_ascii_lowercase().as_str() {
        "txt" => ("TXT", "ink-2", "paper-subtle"),
        "png" => ("PNG", "success-fg", "paper-subtle"),
        "jpg" | "jpeg" => ("JPG", "success-fg", "paper-subtle"),
        _ => return None,
    };
    Some(FileKind {
        label,
        foreground,
        surface,
    })
}

fn file_type_chip(kind: FileKind) -> impl IntoElement {
    view()
        .h(px(14.0))
        .px(px(3.0))
        .flex_shrink_0()
        .justify_center()
        .rounded(px(3.0))
        .bg(move || color(kind.surface))
        .child(
            text(kind.label)
                .text_size(px(9.0))
                .text_color(move || color(kind.foreground))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1),
        )
}

fn large_file_chip(label: String) -> impl IntoElement {
    text(label)
        .px(px(5.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(|| color("apricot-soft"))
        .text_color(|| color("warning-fg"))
        .text_size(px(10.0))
        .number_of_lines(1)
}

#[derive(Clone, PartialEq, Eq)]
struct TreeEntry {
    path: PathBuf,
    depth: usize,
    directory: bool,
    size: Option<u64>,
}

fn tree_rows(
    root: &Path,
    expanded: &[PathBuf],
    depth: usize,
    rows: &mut Vec<TreeEntry>,
    errors: &mut Vec<String>,
) {
    if depth > 24 || rows.len() >= 1000 {
        errors.push("已达到目录显示预算；可关闭部分目录后重试".into());
        return;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(e) => {
            errors.push(format!("{}：{e}", root.display()));
            return;
        }
    };
    let mut entries = entries
        .filter_map(|entry| match entry {
            Ok(e) => Some(e),
            Err(e) => {
                errors.push(e.to_string());
                None
            }
        })
        .take(1001)
        .collect::<Vec<_>>();
    entries.sort_by_key(|e| {
        (
            !e.file_type().is_ok_and(|t| t.is_dir()),
            e.file_name().to_string_lossy().to_ascii_lowercase(),
        )
    });
    for entry in entries {
        if rows.len() >= 1000 {
            errors.push("已显示 1000 项；其余未加载".into());
            break;
        }
        let path = entry.path();
        let kind = entry.file_type().ok();
        let directory = kind.is_some_and(|t| t.is_dir());
        let size = kind
            .filter(|t| t.is_file())
            .and_then(|_| entry.metadata().ok())
            .map(|meta| meta.len());
        rows.push(TreeEntry {
            path: path.clone(),
            depth,
            directory,
            size,
        });
        if directory && expanded.contains(&path) {
            if std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0)
            {
                errors.push(format!("{}：链接或重解析点未展开", path.display()));
            } else {
                tree_rows(&path, expanded, depth + 1, rows, errors);
            }
        }
    }
}
fn failed_workspace(shell: Rc<Shell>, failure: WorkspaceIssue) -> AnyElement {
    let retry = shell.clone();
    let choose = shell.clone();
    let path = display_path(&failure.path);
    let title = if failure.recovered {
        "工作区目录暂不可用"
    } else {
        failure.reason
    };
    let retry_label = if failure.recovered {
        "重试读取"
    } else {
        "重试"
    };
    let close_label = if failure.recovered {
        "关闭工作区"
    } else {
        "关闭提示"
    };
    let mut card = view()
        .p(px(10.0))
        .gap(px(7.0))
        .rounded(px(9.0))
        .border(border_width)
        .border_color(divider)
        .bg(|| color("paper"))
        .child(
            text(title)
                .text_color(|| color("warning-fg"))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(text(path));
    if failure.recovered {
        card = card.child(text(failure.reason).text_color(secondary_foreground));
    }
    card.child(
        view()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .child(
                center_action(nsh_base::button())
                    .child(text(retry_label))
                    .on_press(move |_: &()| {
                        if let Some(failure) = retry.failed_root.get() {
                            retry.load_window_workspace(&failure.path, failure.recovered);
                        }
                    }),
            )
            .child(
                center_action(nsh_base::button())
                    .child(text("重新选择文件夹"))
                    .on_press(move |_: &()| choose.run("texzi.folder.open")),
            )
            .child(
                center_action(nsh_base::button())
                    .child(text(close_label))
                    .on_press(move |_: &()| {
                        if shell
                            .failed_root
                            .with(|failure| failure.as_ref().is_some_and(|f| f.recovered))
                        {
                            shell.close_workspace();
                        } else {
                            shell.failed_root.set(None);
                        }
                    }),
            ),
    )
    .into_element()
}

fn folder(s: Rc<Shell>) -> AnyElement {
    if let Some(failure) = s.failed_root.get() {
        return failed_workspace(s, failure);
    }
    let Some(root) = s.root.get() else {
        return view()
            .rounded(px(9.0))
            .app_class("border-dashed")
            .border(border_width)
            .border_color(divider)
            .bg(|| color("paper").opacity(0.62))
            .p(px(10.0))
            .gap(px(7.0))
            .child(
                text("未打开文件夹")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(font_size("label"))),
            )
            .child(
                text("打开工作区以查看文件")
                    .text_color(secondary_foreground)
                    .text_size(px(font_size("meta"))),
            )
            .child(
                center_action(nsh_base::button())
                    .self_center()
                    .h(px(metric("field")))
                    .px(px(12.0))
                    .rounded(px(7.0))
                    .border(border_width)
                    .border_color(divider)
                    .bg(|| color("control-face"))
                    .text_color(|| color("control-text"))
                    .app_class(CONTROL_STATES)
                    .child(text("打开文件夹"))
                    .on_press(move |_: &()| s.run("texzi.folder.open")),
            )
            .into_element();
    };
    let expanded = s.expanded.get();
    let mut rows = vec![];
    let mut errors = vec![];
    tree_rows(&root, &expanded, 0, &mut rows, &mut errors);
    let root_path = display_path(&root);
    let root_label = root.file_name().map_or_else(
        || root_path.clone(),
        |name| name.to_string_lossy().into_owned(),
    );
    scroll()
        .flex_1()
        .child(
            view()
                .child(
                    view()
                        .h(px(28.0))
                        .flex_row()
                        .px(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .label(root_path)
                        .child(shell_glyph(CHEVRON_DOWN_ICON, 12.0))
                        .child(shell_glyph(FOLDER_ICON, 15.0))
                        .child(
                            text(root_label)
                                .text_size(px(font_size("label")))
                                .font_weight(FontWeight::SEMIBOLD)
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail),
                        ),
                )
                .child((!errors.is_empty()).then(|| text(errors.join("\n"))))
                .child(each(
                    move || rows.clone(),
                    |entry| entry.path.clone(),
                    move |row, _| {
                        let TreeEntry {
                            path,
                            depth,
                            directory,
                            size,
                        } = row.get_untracked();
                        let label = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let open = directory && expanded.contains(&path);
                        let kind = (!directory).then(|| file_kind(&path)).flatten();
                        let s = s.clone();
                        let dirty_shell = s.clone();
                        let dirty_path = path.clone();
                        let dirty = computed(move || {
                            !directory
                                && save_status::opened_document(&dirty_shell, &dirty_path)
                                    .is_some_and(|doc| save_status::is_dirty(&doc))
                        });
                        let accessible_name = label.clone();
                        let highlighted = s.clone();
                        let row_path = path.clone();
                        let selected = computed(move || {
                            highlighted.current().is_some_and(|d| {
                                d.path.with(|p| {
                                    p.as_ref().is_some_and(|current| {
                                        save_status::same_path(current, &row_path)
                                    })
                                })
                            })
                        });
                        nsh_base::button()
                            .w_full()
                            .h(px(28.0))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .justify_start()
                            .pl(px(16.0 + depth as f32 * 14.0))
                            .pr(px(8.0))
                            .rounded(px(7.0))
                            .app_class(CONTROL_STATES)
                            .accessibility_label(move || {
                                Some(SharedString::from(if dirty.get() {
                                    format!("{accessible_name}（未保存）")
                                } else {
                                    accessible_name.clone()
                                }))
                            })
                            .selected(selected)
                            .bg(move || {
                                if selected.get() {
                                    selected_surface()
                                } else {
                                    rgba(0).into()
                                }
                            })
                            .child(directory.then(|| {
                                shell_glyph(
                                    if open {
                                        CHEVRON_DOWN_ICON
                                    } else {
                                        "M10 6l6 6-6 6"
                                    },
                                    12.0,
                                )
                            }))
                            .child(directory.then(|| shell_glyph(FOLDER_ICON, 15.0)))
                            .child(kind.map(file_type_chip))
                            .child(
                                text(label)
                                    .text_color(move || {
                                        color(if selected.get() {
                                            "selected-text"
                                        } else {
                                            "ink-2"
                                        })
                                    })
                                    .app_class(move || {
                                        selected.get().then(|| SharedString::from("font-semibold"))
                                    })
                                    .text_size(px(font_size("label")))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .number_of_lines(1)
                                    .text_overflow(EllipsizeMode::Tail),
                            )
                            .child(size.filter(|&bytes| bytes >= LARGE_BYTES).map(|bytes| {
                                let mib = bytes as f64 / (1024.0 * 1024.0);
                                large_file_chip(if mib >= 1024.0 {
                                    format!("{:.1} GiB", mib / 1024.0)
                                } else {
                                    format!("{mib:.0} MiB")
                                })
                            }))
                            .child(when(
                                move || dirty.get(),
                                || {
                                    view()
                                        .size(px(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(|| color("warning-fg"))
                                },
                            ))
                            .on_press(move |_: &()| {
                                if directory {
                                    s.expanded.update(|es| {
                                        if let Some(at) = es.iter().position(|p| p == &path) {
                                            es.remove(at);
                                        } else {
                                            es.push(path.clone());
                                        }
                                    });
                                } else {
                                    s.open(&path);
                                }
                            })
                    },
                )),
        )
        .into_element()
}

fn palette_commands(
    shell: &Shell,
    registry: &[crate::native_menu::Command],
    query: &str,
    spotlight: bool,
) -> Vec<nsh_base::CommandItem> {
    let matched: Vec<_> = registry
        .iter()
        .filter(|command| supported(&command.id))
        .filter_map(|command| {
            let keys = command.keys.join(" / ");
            (query.is_empty()
                || [&command.name, &command.id, &command.group, &keys]
                    .into_iter()
                    .chain(&command.keywords)
                    .any(|text| text.to_lowercase().contains(query)))
            .then_some((command, keys))
        })
        .collect();
    let rich_ids: Vec<_> = matched
        .iter()
        .map(|(command, _)| command.id.as_str())
        .filter(|id| *id != COPY_MARKDOWN && crate::rich_commands::handles(id))
        .collect();
    let markdown = (!rich_ids.is_empty())
        .then(|| shell.current())
        .flatten()
        .map(|doc| {
            crate::rich_commands::availability_all(
                &doc.gate,
                &doc.source,
                doc.editable_body_ready(),
                &rich_ids,
            )
        });
    let mut entries: Vec<_> = matched
        .into_iter()
        .map(|(command, keys)| {
            let reason = markdown
                .as_ref()
                .and_then(|results| results.get(command.id.as_str()))
                .map_or_else(
                    || shell.blocked(&command.id),
                    |result| result.as_ref().err().cloned(),
                );
            let label = reason.as_ref().map_or_else(
                || command.name.clone(),
                |reason| format!("{} · {reason}", command.name),
            );
            let mut item = nsh_base::CommandItem::new(command.id.clone(), label)
                .keywords([command.id.clone(), command.group.clone()])
                .keywords(command.keywords.iter().cloned())
                .group(if spotlight && reason.is_some() {
                    "命令 · 当前不可用".to_owned()
                } else if spotlight {
                    format!("命令 · {}", command.group)
                } else {
                    command.group.clone()
                })
                .disabled(reason.is_some());
            if !keys.is_empty() {
                item = item.shortcut(keys.clone()).keywords([keys]);
            }
            item
        })
        .collect();
    if spotlight {
        entries.sort_by_key(|entry| entry.disabled);
    }
    entries
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickScope {
    All,
    Commands,
    Files,
    Settings,
}

impl QuickScope {
    fn page(self, backward: bool) -> Self {
        let pages = [Self::All, Self::Commands, Self::Files, Self::Settings];
        let step = if backward { pages.len() - 1 } else { 1 };
        pages[(self as usize + step) % pages.len()]
    }
}

// Reserve the old insets so focus, hover, and selection can change the
// painted edge without moving controls inside a narrow panel.
fn quiet_control_edge() -> AdaptiveColor {
    if border_width().0 > 1.0 {
        color("ink-2")
    } else {
        AdaptiveColor::TRANSPARENT
    }
}

fn quiet_divider_color() -> AdaptiveColor {
    if border_width().0 > 1.0 {
        color("ink-2")
    } else {
        nsh_core::element::tokens()
            .color("divider-hairline")
            .unwrap_or_else(|| color("seam"))
    }
}

fn recessed_surface() -> AdaptiveColor {
    if border_width().0 > 1.0 {
        color("paper-subtle")
    } else {
        nsh_core::element::tokens()
            .color("surface-recessed")
            .unwrap_or_else(|| color("paper-subtle"))
    }
}

fn invalid_search_pattern(message: &str) -> bool {
    // RegexError::Syntax is presented in the existing search-status text.
    message.starts_with("正则表达式在字节 ")
}

fn spotlight_shortcut_cap(label: impl Into<SharedString>, spotlight: bool) -> View {
    shortcut_cap(label).when(spotlight, |cap| {
        cap.border_color(quiet_control_edge).bg(recessed_surface)
    })
}

fn spotlight_scopes(
    active: Signal<QuickScope>,
    command: nsh_core::element::ComponentRef<nsh_base::Command>,
) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(6.0))
        .border_b(border_width)
        .border_color(quiet_divider_color)
        .gap(px(4.0))
        .children(
            [
                (QuickScope::All, "全部"),
                (QuickScope::Commands, "命令"),
                (QuickScope::Files, "文件"),
                (QuickScope::Settings, "设置"),
            ]
            .into_iter()
            .map(|(scope, label)| {
                center_action(nsh_base::button())
                    .h(px(27.0))
                    .px(px(10.0))
                    .rounded_full()
                    .border(border_width)
                    .border_color(quiet_control_edge)
                    .bg(move || {
                        if active.get() == scope {
                            current_color("pill-active")
                        } else {
                            rgba(0).into()
                        }
                    })
                    .text_color(move || {
                        color(if active.get() == scope {
                            "selected-text"
                        } else {
                            "ink-2"
                        })
                    })
                    .app_class(CONTROL_STATES)
                    .selected(move || active.get() == scope)
                    .accessibility_label(format!("搜索范围：{label}"))
                    .child(text(label).text_size(px(font_size("meta"))))
                    .on_press(move |_: &()| {
                        active.set(scope);
                        if let Some(api) = command.api::<nsh_base::CommandApi>() {
                            api.focus();
                        }
                    })
            }),
        )
}

fn spotlight_match(label: &str, query: &str) -> impl IntoElement + use<> {
    let base = text("")
        .number_of_lines(2)
        .text_overflow(EllipsizeMode::Tail);
    let query = query.trim();
    if !query.is_empty() {
        // ASCII folding preserves byte offsets even when the title also contains CJK.
        let offset = if query.is_ascii() {
            label.to_ascii_lowercase().find(&query.to_ascii_lowercase())
        } else {
            label.find(query)
        };
        if let Some(start) = offset {
            let end = start + query.len();
            return base
                .child(text(label[..start].to_owned()))
                .child(
                    text(label[start..end].to_owned())
                        .text_color(|| color("warning-fg"))
                        .bg(|| color("apricot-soft"))
                        .underline()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(text(label[end..].to_owned()));
        }
    }
    base.child(text(label.to_owned()))
}

fn quick_panel(s: Rc<Shell>, mode: &str) -> impl IntoElement + use<> {
    let query = s.palette_query;
    let scope = s.quick_scope;
    let panel = s.panel;
    let command = s.quick_command;
    let composing = s.quick_composing;
    let compact = s.compact_menu();
    let files = quick_lists_files(mode);
    let spotlight = mode == "spotlight";
    let registry = (!files || spotlight)
        .then(crate::native_menu::commands)
        .unwrap_or_default();
    let candidates = s.clone();
    // Background scans may add or reorder rows while the same input is
    // focused. Give a path the same ID for this popup's lifetime.
    let candidate_ids = stored(std::collections::HashMap::<PathBuf, usize>::new());
    let file_candidates = computed(move || {
        let mut quick_paths = std::collections::HashMap::<usize, PathBuf>::new();
        if !files {
            return (Vec::new(), quick_paths);
        }
        let docs = candidates.docs.get();
        let mut known = docs.iter().filter_map(|d| d.path.get()).collect::<Vec<_>>();
        let mut entries = docs
            .iter()
            .map(|d| {
                nsh_base::CommandItem::new(format!("file:{}", d.id), d.name()).group(if spotlight {
                    "文件 · 已打开"
                } else {
                    "已打开"
                })
            })
            .collect::<Vec<_>>();
        let mut add = |path: PathBuf, display: String, group: &'static str| {
            if known
                .iter()
                .any(|old| old.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            {
                return;
            }
            known.push(path.clone());
            let id = candidate_ids.with(|ids| {
                let next = ids.len();
                *ids.entry(path.clone()).or_insert(next)
            });
            let keyword = path.to_string_lossy().into_owned();
            quick_paths.insert(id, path);
            entries.push(
                nsh_base::CommandItem::new(format!("quick:{id}"), display)
                    .keywords([keyword])
                    .group(group),
            );
        };
        for path in candidates.recent.get() {
            add(
                path.clone(),
                path.display().to_string(),
                if spotlight {
                    "文件 · 最近打开"
                } else {
                    "最近打开"
                },
            );
        }
        if candidates.quick_origin.get() == candidates.root.get() {
            for file in candidates.quick_files.get() {
                add(
                    file.path,
                    file.display,
                    if spotlight {
                        "文件 · 当前文件夹"
                    } else {
                        "当前文件夹"
                    },
                );
            }
        }
        (entries, quick_paths)
    });
    let settings = if spotlight {
        settings_view::spotlight_entries().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let command_shell = s.clone();
    let run = s.clone();
    let cancel = s.clone();
    let search = s.clone();
    let notice = s.quick_notice;
    let scanning = s.quick_scanning;
    let scan_details = signal(false);
    let result_count = signal(None);
    let stop = s.clone();
    let description = local_glass_description("muted-readable");
    let content = view()
        .rounded(px(15.0))
        .overflow_hidden()
        .p(border_width)
        .child(
            nsh_base::command()
                .component_ref(&command)
                .clear_query_on_escape(!spotlight)
                .scope_page(move || spotlight.then(|| scope.get() as u32))
                .on_scope_page(move |backward: &bool| {
                    if panel.get_untracked() == "spotlight" {
                        scope.set(scope.get_untracked().page(*backward));
                    }
                })
                .on_result_count_change(move |count: &u32| {
                    if result_count.get_untracked() != Some(*count) {
                        result_count.set(Some(*count));
                    }
                })
                .items(move || {
                    if !files {
                        let folded = query.with(|query| query.trim().to_lowercase());
                        return palette_commands(&command_shell, &registry, &folded, false);
                    }
                    let active = scope.get();
                    let mut items = if !spotlight || matches!(active, QuickScope::All | QuickScope::Files) {
                        file_candidates.with(|(entries, _)| entries.clone())
                    } else {
                        Vec::new()
                    };
                    if spotlight {
                        let folded = query.with(|query| query.trim().to_lowercase());
                        if active == QuickScope::Settings || (active == QuickScope::All && !folded.is_empty()) {
                            items.extend(settings.iter().cloned());
                        }
                        if active == QuickScope::Commands || (active == QuickScope::All && !folded.is_empty()) {
                            items.extend(palette_commands(&command_shell, &registry, &folded, true));
                        }
                    }
                    items
                })
                .accessibility_label(match mode {
                    "spotlight" => "文件、命令或设置搜索结果",
                    "files" => "文件搜索结果",
                    _ => "命令搜索结果",
                })
                .query(move || Some(query.get().into()))
                .placeholder(match mode {
                    "spotlight" => "搜索文件、命令或设置…",
                    "files" => "搜索文件…（> 查找命令）",
                    _ => "搜索命令名称或 ID",
                })
                .auto_focus(true)
                .loading(move || {
                    files && scanning.get()
                        && (!spotlight || matches!(scope.get(), QuickScope::All | QuickScope::Files))
                })
                .search_class("h-8 flex-1 min-w-0")
                .search_bar_class(INPUT_FOCUS_WITHIN)
                .search_bar_style(move |s| {
                    let s = s.h(px(44.0))
                        .flex_row()
                        .items_center()
                        .px(px(if compact { 2.0 } else { 12.0 }))
                        .gap(px(8.0))
                        .rounded(px(12.0));
                    if spotlight {
                        s
                    } else {
                        s.border_b(border_width).border_color(divider)
                    }
                })
                .when(!compact, |command| {
                    command
                        .search_prefix(view().text_color(|| color("iris")).child(shell_glyph(SEARCH_ICON, 16.0)))
                        .search_suffix(spotlight_shortcut_cap("Esc", spotlight))
                })
                .when(spotlight, |panel| panel.after_search(spotlight_scopes(scope, command)))
                .search_accessibility_label(match mode {
                    "spotlight" => SPOTLIGHT_LABEL,
                    "files" => "搜索文件",
                    _ => "搜索命令",
                })
                .list_class("max-h-64")
                .item_class(if spotlight {
                    "border-l-2 border-l-transparent focus:border-l-primary focus:bg-sidebar-accent focus:text-sidebar-accent-foreground disabled:text-(--control-disabled)"
                } else {
                    "focus:bg-sidebar-accent focus:text-sidebar-accent-foreground disabled:text-(--control-disabled)"
                })
                .item_style(|s| s.mx(px(6.0)).px(px(8.0)).py(px(6.0)).rounded(px(8.0)))
                .group_style(|s| s.px(px(12.0)).py(px(4.0)).text_size(px(font_size("meta")))
                    .font_weight(FontWeight::SEMIBOLD).text_color(description))
                .render_item(move |entry: &nsh_base::CommandEntry| {
                    let is_setting = entry.id.starts_with("setting:");
                    let is_file = entry.id.starts_with("file:") || entry.id.starts_with("quick:");
                    let glyph = if is_setting {
                        SETTINGS_ICON
                    } else if is_file {
                        FILES_ICON
                    } else if entry.id.starts_with("texzi.group.") || entry.id.starts_with("texzi.window.") {
                        SPLIT_ICON
                    } else {
                        SOURCE_ICON
                    };
                    let caps = entry.shortcut.as_ref().map(|keys| {
                        keys.split(" / ").take(3)
                            .map(|key| spotlight_shortcut_cap(key.to_owned(), spotlight))
                            .collect::<Vec<_>>()
                    }).unwrap_or_default();
                    let label = entry.label.clone();
                    view()
                        .flex_row()
                        .items_center()
                        .min_h(px(if entry.disabled { 22.0 } else { 30.0 }))
                        .gap(px(8.0))
                        .child(view().w(px(26.0)).h(px(if entry.disabled { 20.0 } else { 26.0 })).flex_shrink_0()
                            .items_center().justify_center().rounded(px(6.0))
                            .bg(|| color("iris-soft")).text_color(|| color("selected-text"))
                            .child(shell_glyph(glyph, 15.0)))
                        .child(view().min_w(px(0.0)).flex_1().child(dynamic(move || {
                            query.with(|query| spotlight_match(&label, query))
                        })))
                        .child((!compact && !caps.is_empty()).then(|| {
                            view().flex_row().gap(px(3.0)).flex_shrink_0().children(caps)
                        }))
                })
                .empty(text("没有匹配结果").p(px(12.0)).text_color(description))
                .on_query_focus(move |focused: &bool| {
                    if !focused {
                        composing.set(false);
                    }
                })
                .on_query_composition(move |active: &bool| {
                    composing.set(*active);
                })
                .on_query_change(move |q: &SharedString| {
                    if let Some(command) = files.then(|| q.strip_prefix('>')).flatten() {
                        query.set(command.trim_start().to_owned());
                        search.panel.set("commands".into());
                    } else {
                        query.set(q.to_string());
                    }
                })
                .on_select(move |id: &SharedString| {
                    if composing.get() {
                        return;
                    }
                    let selected_path = id
                        .strip_prefix("quick:")
                        .and_then(|s| s.parse::<usize>().ok())
                        .and_then(|i| file_candidates.with_untracked(|(_, paths)| paths.get(&i).cloned()));
                    run.hide_quick();
                    if let Some(id) = id.strip_prefix("file:").and_then(|s| s.parse::<u64>().ok()) {
                        run.activate_primary(id);
                        run.restore_editor_focus();
                    } else if let Some(path) = selected_path {
                        run.open(&path);
                        run.restore_editor_focus();
                    } else if let Some(setting) = id.strip_prefix("setting:") {
                        if let Some(setting) = settings::ENABLED.iter().copied().find(|item| *item == setting) {
                            run.run_checked("texzi.navigation.quickOpen", |shell| {
                                shell.settings_view.locate(setting);
                                shell.open_settings(true);
                            });
                        }
                    } else {
                        run.run(id);
                        if run.panel.get().is_empty()
                            && !run.modal.get()
                            && !run.current().is_some_and(|d| d.controls.open())
                        {
                            run.restore_editor_focus();
                        }
                    }
                })
                .on_cancel(move |_: &()| cancel.close_panel()),
        )
        .child(
            view()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(6.0))
                .border_t(border_width)
                .border_color(move || {
                    if spotlight { quiet_control_edge() } else { color("chrome-edge") }
                })
                .child(view().flex_row().flex_wrap().items_center().justify_between().gap(px(4.0))
                    .child(spotlight.then(|| {
                        text(move || result_count.get().map_or_else(String::new, |count| {
                            format!("{count} 项结果")
                        }))
                        .text_color(description)
                        .text_size(px(font_size("meta")))
                        .tabular_nums()
                    }))
                    .child(text(if spotlight {
                        "Tab / Shift+Tab 切换范围 · ↑↓ 选择 · Enter 打开或执行 · Esc 关闭"
                    } else {
                        "↑↓ 选择 · Enter 打开或执行 · Esc 关闭"
                    })
                        .text_color(description).text_size(px(font_size("meta"))))
                    .child(when(move || files && scanning.get(), move || {
                        let stop = stop.clone();
                        center_action(nsh_base::button()).flex_shrink_0()
                            .child(text("取消目录扫描").text_size(px(font_size("meta"))))
                            .on_press(move |_: &()| stop.cancel_quick(true))
                    })))
                .child(when(move || files && notice.with(|status| !status.summary.is_empty()), move || {
                    view().flex_row().items_center().gap(px(6.0))
                        .child(text(move || notice.with(|status| {
                            if status.counts.is_empty() {
                                status.summary.clone()
                            } else {
                                format!("{} · {}", status.summary, status.counts)
                            }
                        }))
                        .flex_1().min_w(px(0.0)).text_color(description).text_size(px(font_size("meta"))))
                        .child(when(move || notice.with(|status| !status.detail.is_empty()),
                            move || scan_detail_button("目录扫描详情", scan_details)))
                }))
                .child(when(
                    move || files && scan_details.get() && notice.with(|status| !status.detail.is_empty()),
                    move || scroll().max_h(px(90.0)).min_h(px(0.0)).child(
                        view().gap(px(3.0)).text_color(description).text_size(px(font_size("meta")))
                            .child(text(move || notice.with(|status| status.budget.clone())))
                            .child(text(move || notice.with(|status| status.detail.clone())))
                    ),
                )),
        );
    // Clip the controls after the glass has sampled the surrounding workbench.
    view()
        .relative()
        .child(local_glass_surface(px(15.0)))
        .child(content)
}

fn scan_detail_button(label: &'static str, expanded: Signal<bool>) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(label)
        .accessibility_state(move || nsh_core::AccessibilityState {
            expanded: Some(expanded.get()),
            ..Default::default()
        })
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(5.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .child(
            text(move || {
                if expanded.get() {
                    "收起详情"
                } else {
                    "详情"
                }
            })
            .text_size(px(font_size("meta"))),
        )
        .on_press(move |_: &()| expanded.update(|open| *open = !*open))
}

fn open_folder_result(shell: &Rc<Shell>, hit: &SearchHit) {
    if !sidebar_search::folder_current(shell) {
        return;
    }
    shell.folder_match.set(None);
    shell.sidebar_selected.set(None);
    let Some(root) = shell.root.get() else { return };
    let opened = || -> Result<_, String> {
        let path = hit.path.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
            return Err("文件已移出当前工作区，请重新搜索".into());
        }
        let matches = |doc: &Rc<Document>| {
            doc.path.with(|p| {
                p.as_ref()
                    .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            })
        };
        let doc = if let Some(current) = shell.current().filter(&matches) {
            current
        } else if let Some(right) = shell.split.get().filter(&matches) {
            shell.focus_group(2);
            right
        } else {
            shell.open_canonical_with_view(path, None)?
        };
        if !doc.editable_body_ready() {
            return Err("文件已改为只读分页，请按当前文件状态查看".into());
        }
        let (snapshot, _) = doc.source.search_snapshot()?;
        let range = hit
            .verified_range(&snapshot.body)
            .ok_or("正文已变化，请重新搜索")?;
        doc.gate.to_source();
        if doc.gate.rich_mode.get() {
            return Err(doc.gate.status.get());
        }
        doc.source
            .find_select(snapshot.revision.0, std::slice::from_ref(&hit.source_match))?;
        shell.folder_match.set(Some(OpenedFolderMatch {
            second: shell.second_active.get(),
            document: doc.id,
            revision: snapshot.revision.0,
            range,
        }));
        shell
            .sidebar_selected
            .set(Some((hit.path.clone(), hit.source_match.clone())));
        Ok(doc)
    };
    let doc = match opened() {
        Ok(doc) => doc,
        Err(error) => {
            shell
                .search_notice
                .set(format!("定位搜索结果失败：{error}").into());
            return;
        }
    };
    shell.restore_editor_focus();
    let owner = shell.owner;
    let shell = shell.clone();
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if shell
                .current()
                .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                && !doc.displayed_rich()
                && let Some(editor) = doc.reference.api::<EditorApi>()
            {
                editor.reveal_primary_caret(None);
            }
        });
    });
}

fn panel(s: Rc<Shell>) -> Option<AnyElement> {
    let mode = s.panel.get();
    if matches!(
        mode.as_str(),
        "" | "folder" | text_transform_panel::PANEL | language_picker::PANEL
    ) || is_quick_panel(&mode)
        || find_panel::is_open(&mode)
    {
        return None;
    }
    if mode == line_endings::PANEL {
        return Some(line_endings::panel(s));
    }
    if mode == goto_line::PANEL {
        return Some(goto_line::panel(s));
    }
    let close = s.clone();
    let mut panel = view().p(px(8.0)).gap(px(8.0)).bg(frame).child(
        center_action(nsh_base::button())
            .child(text("关闭面板（Esc）"))
            .on_press(move |_: &()| close.close_panel()),
    );
    if mode == "groups" {
        let first = s.clone();
        let second = s.clone();
        let exists = s.split.get().is_some();
        panel = panel
            .child(
                center_action(nsh_base::button())
                    .child(text("编辑组 1"))
                    .on_press(move |_: &()| {
                        first.focus_group(1);
                        first.panel.set(String::new());
                    }),
            )
            .child(
                center_action(nsh_base::button())
                    .child(text(if exists {
                        "编辑组 2"
                    } else {
                        "编辑组 2（不存在）"
                    }))
                    .disabled(!exists)
                    .on_press(move |_: &()| {
                        second.focus_group(2);
                        second.panel.set(String::new());
                    }),
            );
    }
    Some(panel.into_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_shortcuts_are_individual_valid_keystrokes() {
        for (stroke, _) in SHELL_SHORTCUTS {
            assert!(!stroke.contains(' '));
            nsh_core::keymap::Keystroke::parse_with(stroke, false).unwrap();
        }
    }
    #[test]
    fn directory_search_reports_real_file_hits_and_honors_cancellation() {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/app_shell/sidebar_search.rs");
        let report = sidebar_search::scan_folder(
            path.clone(),
            "fn scan_folder".into(),
            SearchFlags::default(),
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(report.scanned, 1);
        assert!(!report.hits.is_empty());
        for hit in &report.hits {
            assert_eq!(hit.path, path);
            assert!(hit.line > 1);
            assert_eq!(&hit.text[hit.matched.clone()], "fn scan_folder");
        }
        let long = format!("{}关键字与正文", "前".repeat(240));
        let start = long.find("关键字").unwrap();
        let hit = SearchHit::preview(
            &path,
            &texzi_search::Rope::from_str(&long),
            start..start + "关键字".len(),
            None,
        );
        assert_eq!(&hit.text[hit.matched], "关键字");
        let body = texzi_document::Body::import_utf8("first\r\n😀关键字!", Default::default());
        let start = "first\n😀".len();
        let hit = SearchHit::preview(
            &path,
            body.source(),
            start..start + "关键字".len(),
            Some(Arc::new(sidebar_search::FileStamp::new(body.source()))),
        );
        let range = hit.verified_range(&body).unwrap();
        assert_eq!(
            (range.start.line, range.start.column, range.end.column),
            (1, 2, 5)
        );
        let changed = texzi_document::Body::import_utf8("first\n😀关键符!", Default::default());
        assert!(hit.verified_range(&changed).is_none());
        let status = report.status();
        assert_eq!(
            status.summary,
            format!("搜索完成 · 命中 {} 处", report.hits.len())
        );
        assert!(status.counts.contains("1 个 UTF-8 文本"));
        assert!(status.budget.contains("200 处"));
        assert!(!report.cancelled);
        let report = sidebar_search::scan_folder(
            path,
            "fn scan_folder".into(),
            SearchFlags::default(),
            Arc::new(AtomicBool::new(true)),
        );
        assert!(report.cancelled);
        assert!(report.hits.is_empty());
        assert_eq!(report.scanned, 0);
        assert_eq!(report.status().summary, "已取消 · 命中 0 处");
    }
}
