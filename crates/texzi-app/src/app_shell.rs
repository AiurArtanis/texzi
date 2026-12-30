//! Application shell. Native menus and the palette share command identities.
#[cfg(test)]
mod activity_geometry_tests;
mod blitz;
#[cfg(windows)]
pub(crate) use blitz::{BLITZ_KEYBOARD_INPUT_ID, WORK_AREA_WINDOW};
mod bookmarks;
mod bookshelf;
mod bookshelf_new_file;
mod breadcrumbs;
mod caption_art;
mod compare_docs;
mod directory_watch;
mod draft_close;
mod external_change;
mod file_actions;
mod file_location;
pub(crate) mod find_panel;
mod folder_motion;
mod frame_context;
mod frontmatter_card;
mod fullscreen_zen;
mod goto_line;
mod reading;
use sidebar_search::results;
mod hints;
#[cfg(all(test, windows))]
mod icon_slot_tests;
mod language_picker;
mod large_file;
mod line_endings;
mod link_completion;
mod list_display;
mod mode_switch;
pub(crate) mod notifications;
mod outline_panel;
#[cfg(all(test, windows))]
mod reading_column_tests;
mod rich_block_menu;
mod rich_equation;
#[cfg(test)]
mod rich_form_tests;
mod rich_slash;
mod rich_slash_insert;
mod rich_toolbar;
mod save_overwrite;
mod save_status;
#[cfg(test)]
mod settings_feedback_tests;
mod sidebar_search;
#[path = "source_highlight.rs"]
mod source_highlight;
mod split_tabs;
mod splitter;
mod spotlight;
#[cfg(test)]
mod spotlight_tests;
mod tab_actions;
mod tab_drag;
mod tab_handoff;
#[cfg(test)]
mod tab_scroll_tests;
#[cfg(all(test, windows))]
mod table_header_fill_tests;
mod table_hud;
pub(crate) mod taskbar;
mod templates;
mod text_transform_panel;
mod title_menu;
mod toolbox;
mod update_msix;
mod update_native;
mod update_release;
mod updates;
pub(crate) mod viewer;
mod wiki_navigation;
pub(crate) mod window_metrics;
mod workbench_chrome;
mod workbench_switch_motion;
mod workspace_menu;
mod workspace_motion;
mod writing_modes;
mod zen_count;
use crate::editor_owner::SaveError;
use crate::native_menu::{MenuGroup, SHELL_SHORTCUTS};
use crate::settings;
use crate::workspace::{StartupLaunchRequest, StartupMode, resolve_workspace_root};
use crate::{
    editor_owner::NativeView,
    rich_owner::{FocusSelection, ModeGate},
};
use large_file::{LARGE_BYTES, LargeFile};
#[cfg(test)]
use nsh_base::editor::ExternalSelections;
use nsh_base::{
    editor::{Editor, EditorApi, EditorCommand, ExternalDocument},
    rich_editor::view::RichEditorApi,
};
use nsh_core::{
    AccessibilityRole, EllipsizeMode, PointerEvents,
    desktop::{WindowAttributes, WindowMode},
    element::{
        Composition,
        desktop::{MenuItem, WindowRef, current_window, popup_menu_at},
        image, input, scroll,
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
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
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
pub(crate) use session_recovery::Launch;
#[path = "settings_view.rs"]
mod settings_view;
mod shortcut_routes;

#[cfg(test)]
pub(super) fn settings_material_fixture() -> impl IntoElement {
    let state = Rc::new(settings_view::SettingsView::new());
    state.locate(settings::PALETTE);
    settings_view::content(
        Rc::new(settings::Settings::new()),
        state,
        signal(None),
        signal(false),
        None,
    )
}

use crate::origami::{
    CONTROL_STATES, INPUT_FOCUS_WITHIN, border_width, center_action, color, current_color,
    font_size, form_input, input_focus, local_glass_description, local_glass_surface,
    local_glass_surface_when, metric, shell_border, shell_divider,
};
const TITLE_ICON_WIDTH: f32 = 44.0;
const TITLE_WORKSPACE_BUTTON: f32 = 30.0;
const TITLE_COMPACT_WORKSPACE: f32 = 106.0;
const TITLE_MIN_INLINE_WORKSPACE: f32 = 150.0;
const TITLE_MENU_WIDTH: f32 = 50.0;
const TITLE_SEARCH_GAP: f32 = 10.0;
const TITLE_DRAG_MIN: f32 = 18.0;
const SPOTLIGHT_PANEL: &str = "spotlight";
const SPOTLIGHT_LABEL: &str = "命令面板";
const NO_PAGED_PREVIEW: &str = "当前文档没有可用的只读分页入口。";

struct QuickFocusOrigin {
    document: Weak<Document>,
    second: bool,
    rich: bool,
    selection: Option<FocusSelection>,
}

struct TrackedFileLocation {
    path: PathBuf,
    pinned: Arc<file_location::FileLocation>,
}

#[derive(Clone, PartialEq)]
struct SearchHit {
    path: PathBuf,
    line: usize,
    column: usize,
    text: String,
    matched: Range<usize>,
    source_match: Range<usize>,
    adjacent: Option<(String, String)>,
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
    no_matches: bool,
    summary: String,
    counts: String,
    budget: String,
    detail: String,
    limited: bool,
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
            crate::i18n::text("shell.scanCanceled")
        } else {
            crate::i18n::text("shell.scanComplete")
        };
        let summary = if report.limited {
            crate::i18n::format("scan.incomplete", &[("completion", &completion)])
        } else {
            completion.to_owned()
        };
        let counts = crate::i18n::format(
            "scan.counts",
            &[
                ("candidates", &report.files.len()),
                ("scanned", &report.scanned),
                ("skipped", &report.skipped),
            ],
        );
        let budget = crate::i18n::format(
            "scan.budget",
            &[
                ("entries", &limits.max_entries),
                ("files", &limits.max_files),
            ],
        );
        let mut detail = crate::i18n::format("folders.quickDetail", &[("count", &report.excluded)]);
        detail.push_str(crate::i18n::text("shell.linksAreSkipped"));
        if !report.errors.is_empty() {
            detail.push('\n');
            detail.push_str(&report.errors.join("\n"));
        }
        if report.errors_omitted > 0 {
            detail.push_str(&crate::i18n::format(
                "scan.omitted",
                &[("count", &report.errors_omitted)],
            ));
        }
        Self {
            summary,
            counts,
            budget,
            detail,
            limited: report.limited && !report.cancelled,
            no_matches: false,
        }
    }
}

const FOLDER_SEARCH_HITS: usize = 200;
const FOLDER_SEARCH_BYTES: usize = texzi_app::folder_subject::LIMIT;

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
        crate::i18n::text("shell.saveAsNewFile")
    } else {
        crate::i18n::text("shell.saveNewFile")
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
            dialog = dialog.file_name(crate::i18n::format(
                "document.copy",
                &[("stem", &stem.to_string_lossy()), ("extension", &extension)],
            ));
        }
    }
    if crate::i18n::current() == crate::i18n::Language::English {
        nsh_platform_windows::with_english_document_save_types(dialog)
    } else {
        nsh_platform_windows::with_document_save_types(dialog)
    }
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
    untitled_number: Cell<Option<u64>>,
    path: Signal<Option<PathBuf>>,
    language_mode: Signal<source_highlight::LanguageMode>,
    source: Rc<NativeView>,
    gate: Rc<ModeGate>,
    large: Option<Rc<LargeFile>>,
    reference: ComponentRef<Editor>,
    source_editor_laid_out: Signal<bool>,
    editing_focus: Signal<Option<bool>>,
    toolbar_request: Cell<Option<Signal<Option<nsh_base::rich_editor::view::RichEditorBlockMenu>>>>,
    rich_reference: ComponentRef<nsh_base::rich_editor::view::RichEditor>,
    controls: RichControlSet,
    frontmatter: frontmatter_card::State,
    wrap: Signal<Option<bool>>,
    tab_size: Signal<Option<u32>>,
    retained_scroll: Signal<Option<(bool, f32, f32)>>,
    source_anchor: Cell<Option<nsh_base::editor::EditorScrollAnchor>>,
    folded_blocks: RefCell<Option<(u64, Vec<u32>)>>,
    auto_save: Rc<auto_save::State>,
    pending_mode: Signal<Option<bool>>,
    restoring_rich: Cell<bool>,
    import_complete: Cell<bool>,
    body: ElementRef,
    page_zoom: workspace_motion::PageZoom,
    reading: reading::State,
    auxiliary: outline_panel::PaneState,
}
// Use the tested, opaque contrast pair only on syntax-highlighted source.
// Plain buffers, other inputs and Windows contrast schemes retain their own selection.
fn code_overlays(syntax: &str) -> bool {
    syntax != "plaintext"
        && nsh_core::element::tokens().number("workbench-high-contrast") != Some(1.0)
}

fn source_selection_style(syntax: &str) -> nsh_base::editor::EditorStyles {
    let mut styles = nsh_base::editor::EditorStyles::default();
    if code_overlays(syntax) {
        styles.selection = Some(
            nsh_core::element::Style::default()
                .with(
                    nsh_core::StyleKey::BackgroundColor,
                    nsh_core::PropertyValue::Color(Some(
                        crate::origami::current_color("selected-bg").into(),
                    )),
                )
                .into(),
        );
    }
    styles
}

fn code_hit_class(current: bool) -> &'static str {
    if current {
        "bg-(--active-hit-bg) underline decoration-(--apricot) decoration-2"
    } else {
        "bg-(--active-hit-bg) underline decoration-(--apricot) decoration-1"
    }
}

impl Document {
    fn editable_body_ready(&self) -> bool {
        self.large.is_none()
    }

    fn needs_close_confirmation(&self) -> bool {
        self.large.as_ref().map_or_else(
            || self.source.is_dirty().unwrap_or(true),
            |large| large.restored_draft.get().is_some() || large.page_dirty(),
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
                .unwrap_or_else(|| self.untitled_name())
        })
    }

    fn untitled_name(&self) -> String {
        crate::i18n::format(
            "document.untitled",
            &[("number", &self.untitled_number.get().unwrap_or(self.id))],
        )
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
    BlockActions,
    Link,
    Image,
    Table,
    CodeLanguage,
    ExitCode,
    Indent(bool),
}

impl FormatAction {
    fn resolve_indent(self, code_block: bool) -> Self {
        match self {
            Self::Indent(outdent) if !code_block => Self::Command(if outdent {
                crate::rich_commands::OUTDENT_LIST
            } else {
                crate::rich_commands::INDENT_LIST
            }),
            other => other,
        }
    }

    fn command_id(self) -> Option<&'static str> {
        match self {
            Self::Command(id) => Some(id),
            Self::Link => Some("texzi.markdown.insertLink"),
            Self::CodeLanguage => Some("texzi.markdown.setCodeLanguage"),
            Self::ExitCode => Some("texzi.markdown.exitCodeBlock"),
            _ => None,
        }
    }
}

const COPY_MARKDOWN: &str = "texzi.markdown.copyMarkdown";

const FORMAT_ACTIONS: &[(&str, FormatAction)] = &[
    (
        "richtoolbar.bold",
        FormatAction::Command("texzi.markdown.bold"),
    ),
    (
        "richtoolbar.italic",
        FormatAction::Command("texzi.markdown.italic"),
    ),
    (
        "richtoolbar.strikethrough",
        FormatAction::Command("texzi.markdown.strikethrough"),
    ),
    (
        "richtoolbar.inlineCode",
        FormatAction::Command("texzi.markdown.inlineCode"),
    ),
    ("shell.paragraphStyle", FormatAction::Paragraph),
    ("shell.blockActions", FormatAction::BlockActions),
    ("richtoolbar.insertOrEditLink", FormatAction::Link),
    ("shell.imageProperties", FormatAction::Image),
    ("shell.tableActions", FormatAction::Table),
    ("shell.codeLanguage", FormatAction::CodeLanguage),
    ("shell.exitCodeBlock", FormatAction::ExitCode),
    ("shell.indent", FormatAction::Indent(false)),
    ("shell.outdent", FormatAction::Indent(true)),
    (
        "shell.normalizeChineseAndEnglishSpacing",
        FormatAction::Command("texzi.markdown.spaceCjk"),
    ),
    (
        "shell.moveMarkdownBlockUp",
        FormatAction::Command("texzi.markdown.moveBlockUp"),
    ),
    (
        "shell.moveMarkdownBlockDown",
        FormatAction::Command("texzi.markdown.moveBlockDown"),
    ),
    (
        "shell.copyAsMarkdownEntireDocumentIsSelected",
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

// Reduced editor fixtures have no settings or Shell, so mount the default
// window commands with the same priority as the full workbench.
#[cfg(test)]
fn bind_shell_shortcuts(run: Rc<dyn Fn(&str)>) {
    for &(key, id) in SHELL_SHORTCUTS {
        let run = run.clone();
        on_key_with(
            key,
            shortcut_routes::binding_options(id, false, false),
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
    next_untitled: Cell<u64>,
    closed: RefCell<Vec<ClosedTab>>,
    imports: large_file::ImportQueue,
    root: Signal<Option<PathBuf>>,
    workspace_history: Signal<Vec<PathBuf>>,
    failed_root: Signal<Option<WorkspaceIssue>>,
    sidebar: Signal<bool>,
    toolbox_open: Signal<bool>,
    sidebar_width: Signal<f32>,
    toolbox_width: Signal<Option<f32>>,
    compact_drawer: Signal<bool>,
    notice: Signal<String>,
    reading_notice: Signal<Option<reading::Notice>>,
    notifications: Rc<notifications::Center>,
    panel: Signal<String>,
    line_endings_target: Cell<Option<(u64, bool)>>,
    line_endings_cancel: ElementRef,
    goto_line: goto_line::State,
    compare: Rc<compare_docs::State>,
    results: results::State,
    viewer: viewer::State,
    language_picker: language_picker::State,
    templates: templates::State,
    text_transform: text_transform_panel::State,
    palette_query: Signal<String>,
    quick_scope: Signal<QuickScope>,
    quick_all_miss: Signal<bool>,
    quick_generation: Cell<u64>,
    link_index_epoch: Cell<u64>,
    link_scans: RefCell<HashMap<u64, std::sync::Weak<link_completion::Scan>>>,
    quick_focus_origin: RefCell<Option<QuickFocusOrigin>>,
    quick_command: ComponentRef<nsh_base::Command>,
    quick_composing: Signal<bool>,
    open_title_menu: Signal<Option<title_menu::Selection>>,
    title_menu_target: Signal<Option<nsh_platform_windows::TextMenuTarget>>,
    title_menu_generation: Cell<u64>,
    find_panel: find_panel::State,
    blitz: Rc<blitz::Blitz>,
    updates: Rc<updates::Controller>,
    zen: Signal<bool>,
    zen_window: fullscreen_zen::WindowSession,
    source_ref: Cell<Option<ComponentRef<Editor>>>,
    modal: Rc<Cell<bool>>,
    draft_dialog_host: ElementRef,
    draft_close_focus_epoch: Cell<u64>,
    auto_saving: Signal<Option<u64>>,
    saving_explicitly: Signal<bool>,
    save_clock: Signal<Option<Rc<save_status::SaveClock>>>,
    last_save_receipt: Signal<Option<save_status::SaveReceipt>>,
    split: Signal<Option<Rc<Document>>>,
    shelf_pair: Signal<Option<split_tabs::ShelfPair>>,
    tab_actions: tab_actions::State,
    files: file_actions::State,
    tab_drag: tab_drag::State,
    handoff_pending: Signal<bool>,
    handoff_resume: RefCell<Option<tokio::sync::oneshot::Sender<()>>>,
    library_drop: workspace_motion::LibraryDrop,
    settings_pane: Signal<Option<tab_drag::Edge>>,
    sidebar_focus: Signal<bool>,
    sidebar_host: ElementRef,
    library_launcher: ElementRef,
    folder_search_input: ElementRef,
    folder_replace: sidebar_search::ReplaceController,
    tracked_file_locations: RefCell<HashMap<u64, TrackedFileLocation>>,
    checking_file_locations: Cell<bool>,
    polling_contents: Cell<bool>,
    disk_checks: RefCell<HashMap<u64, external_change::Check>>,
    disk_reads: RefCell<HashMap<u64, Arc<external_change::Reading>>>,
    closed_file_locations: RefCell<HashMap<u64, file_location::ClosedLocation>>,
    writing_modes: writing_modes::State,
    split_down: Signal<bool>,
    preferred_split: Signal<bool>,
    split_share: Signal<f32>,
    second_active: Signal<bool>,
    expanded: Signal<Vec<PathBuf>>,
    folder_transitions: Signal<Vec<folder_motion::Transition>>,
    hits: Signal<Vec<SearchHit>>,
    search_scope: Signal<sidebar_search::SearchScope>,
    search_query: Signal<String>,
    search_origin: Signal<Option<(PathBuf, String, SearchFlags)>>,
    search_flags: Signal<SearchFlags>,
    search_generation: Cell<u64>,
    search_snapshot: RefCell<Option<sidebar_search::SearchReport>>,
    search_rules: Signal<crate::quick_open::FolderRules>,
    search_help: Signal<bool>,
    search_composing: Signal<bool>,
    sidebar_selected: Signal<Option<(PathBuf, Range<usize>)>>,
    search_notice: Signal<SearchStatus>,
    folder_match: Signal<Option<OpenedFolderMatch>>,
    searching: Signal<bool>,
    search_cancel: RefCell<Option<Arc<AtomicBool>>>,
    recent: Signal<Vec<PathBuf>>,
    quick_files: Signal<Vec<crate::quick_open::Candidate>>,
    quick_origin: Signal<Option<PathBuf>>,
    limited_scan: RefCell<Option<(PathBuf, std::time::Instant)>>,
    quick_notice: Signal<SearchStatus>,
    quick_scanning: Signal<bool>,
    quick_cancel: RefCell<Option<Arc<AtomicBool>>>,
    quick_rules: RefCell<crate::quick_open::FolderRules>,
    discovery_epoch: Signal<u64>,
    discovery_watch: RefCell<Option<directory_watch::Watch>>,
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

enum CloseHistory {
    Remember,
    SavedCopy(PathBuf),
    Forget,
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
        if self.settings_active()
            || self.viewer.active.get()
            || self.viewer.expanded()
            || self.results.active.get().is_some()
        {
            return None;
        }
        self.selected_document()
    }

    fn selected_document(&self) -> Option<Rc<Document>> {
        if self.second_active.get() {
            self.visible_split().or_else(|| self.primary())
        } else {
            self.primary()
        }
    }

    fn visible_split(&self) -> Option<Rc<Document>> {
        if self.shelf_pair.get().is_some_and(|pair| pair.suspended) {
            None
        } else {
            self.split.get()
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
        self.cancel_quick(false);
        if self.panel.get_untracked() != "folder" {
            self.panel.set(String::new());
        }
        self.leave_editor_document(None);
        self.goto_line.advance_focus();
        self.viewer.deactivate(self);
        self.results.active.set(None);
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
            self.settings_pane.set(None);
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
        self.viewer.deactivate(self);
        self.results.active.set(None);
        if self.settings_active() {
            // Changing tabs can leave the numeric input without delivering Blur.
            self.settings_view
                .commit_font_size(&self.settings, self.root);
            self.settings_tab.set(SettingsTab::Inactive);
        }
    }

    fn press_primary_tab(self: &Rc<Self>, id: u64) {
        if self.handoff_pending.get() {
            return;
        }
        // Re-selecting the visible tab leaves its editor mounted, so no mount
        // callback will take focus back from the tab button.
        let remount = self.settings_active() || self.viewer.active.get();
        let reselect = self.active.get() == id && !self.second_active.get();
        self.activate_primary(id);
        if remount {
            self.restore_editor_focus();
        } else if reselect && !self.modal.get() && !self.panel.with(|mode| is_quick_panel(mode)) {
            self.focus_active_page();
        }
    }

    fn activate_primary(&self, id: u64) {
        self.close_navigation_drawer();
        self.leave_editor_document(Some(id));
        if let Some(previous) = self.primary().filter(|previous| previous.id != id) {
            session_recovery::keep_scroll(&previous);
        }
        if let Some(mut pair) = self.shelf_pair.get_untracked() {
            if self.is_bookshelf() || pair.suspended {
                if !pair.suspended {
                    pair.second_active = self.second_active.get_untracked();
                    if let Some(secondary) = self.visible_split() {
                        session_recovery::keep_scroll(&secondary);
                    }
                }
                pair.suspended = id != pair.primary;
            } else {
                pair.primary = id;
            }
            self.shelf_pair.set(Some(pair));
        }
        self.active.set(id);
        self.second_active.set(false);
        self.show_documents();
    }

    fn activate_shelf_pair(self: &Rc<Self>, primary: u64, second: bool) {
        let Some(mut pair) = self
            .shelf_pair
            .get_untracked()
            .filter(|pair| pair.primary == primary)
        else {
            return;
        };
        if self.split.get_untracked().is_none() {
            return;
        }
        let target = if second { pair.secondary } else { pair.primary };
        self.leave_editor_document(Some(target));
        if let Some(previous) = self.current().filter(|previous| previous.id != target) {
            session_recovery::keep_scroll(&previous);
        }
        self.close_navigation_drawer();
        pair.suspended = false;
        pair.second_active = second;
        self.shelf_pair.set(Some(pair));
        self.active.set(primary);
        self.second_active.set(second);
        self.show_documents();
        self.restore_editor_focus();
    }

    fn focus_open_document(self: &Rc<Self>, id: u64) -> bool {
        if self.handoff_pending.get() || self.modal.get() {
            return false;
        }
        if let Some(pair) = self.shelf_pair.get_untracked()
            && (id == pair.primary || id == pair.secondary)
        {
            let second = if pair.primary == pair.secondary {
                if pair.suspended {
                    pair.second_active
                } else {
                    self.second_active.get()
                }
            } else {
                id == pair.secondary
            };
            self.activate_shelf_pair(pair.primary, second);
            return true;
        }
        if !self.docs.with(|docs| docs.iter().any(|doc| doc.id == id)) {
            return false;
        }
        self.activate_primary(id);
        self.restore_editor_focus();
        true
    }

    fn leave_editor_document(&self, next: Option<u64>) {
        if let Some(previous) = self.current().filter(|doc| Some(doc.id) != next) {
            previous.auto_save.leave_document();
        }
    }

    fn body_blurred(&self, doc: &Document, second: bool, rich: bool) {
        if !self.owner.is_live() {
            return;
        }
        clear_editor_focus(doc.editing_focus, rich);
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
        if !self.owner.is_live() {
            return;
        }
        self.goto_line.advance_focus();
        let shown = if second {
            self.visible_split()
        } else {
            self.primary()
        };
        if (!self.settings_active() || self.settings_pane.get().is_some())
            && shown.is_some_and(|shown| Rc::ptr_eq(&shown, doc))
            && doc.displayed_rich() == rich
        {
            if self.settings_pane.get().is_some() {
                self.settings_view.cancel_recording();
                self.settings_tab.set(SettingsTab::Inactive);
            }
            self.leave_editor_document(Some(doc.id));
            self.second_active.set(second);
            doc.editing_focus.set(Some(rich));
            doc.auto_save.focus_editor(second, rich);
        }
    }

    fn leave_second_group(&self) {
        self.leave_editor_document(self.primary().map(|doc| doc.id));
        self.split.set(None);
        self.shelf_pair.set(None);
        self.recovery_split.borrow_mut().take();
        self.second_active.set(false);
    }

    fn step_document_tab(self: &Rc<Self>, forward: bool) {
        tab_actions::step(self, forward);
    }

    fn preference(&self, id: &str) -> serde_json::Value {
        self.settings.effective(id, self.root.get().as_deref()).0
    }

    fn is_bookshelf(&self) -> bool {
        self.preference(settings::WORKBENCH_LAYOUT) == "bookshelf"
    }

    fn toggle_workbench_layout(&self) {
        let layout = if self.preference(settings::WORKBENCH_LAYOUT) == "bookshelf" {
            "modern"
        } else {
            "bookshelf"
        };
        if !self
            .settings
            .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
            && let Some(error) = self.settings.error.get()
        {
            self.notifications.post(
                "workbench-layout",
                notifications::Severity::Warning,
                crate::i18n::Message::Resource("shell.layoutNotSaved"),
                error,
                None,
            );
        }
    }

    fn remember_split_axis(&self, down: bool) {
        let direction = if down { "down" } else { "right" };
        if !self
            .settings
            .apply(settings::SPLIT_DIRECTION, None, Some(direction.into()))
            && let Some(error) = self.settings.error.get()
        {
            self.notifications.post(
                "split-axis",
                notifications::Severity::Warning,
                crate::i18n::Message::Resource("shell.splitDirectionNotSaved"),
                error,
                None,
            );
        }
    }

    fn source_wrap(&self, doc: &Document) -> bool {
        !doc.source_wrap_limited() && self.source_wrap_preference(doc)
    }

    fn source_kind(doc: &Document) -> &'static str {
        if doc.is_markdown() {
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
        }
    }

    fn source_wrap_preference(&self, doc: &Document) -> bool {
        doc.wrap
            .get()
            .unwrap_or_else(|| self.preference(Self::source_kind(doc)) == "on")
    }

    fn source_font_size(&self) -> f32 {
        self.preference(settings::FONT_SIZE).as_u64().unwrap() as f32
            / window_metrics::ui_scale(&self.settings)
    }

    fn rich_body_font_size(&self) -> f32 {
        let (size, scope) = self
            .settings
            .effective(settings::FONT_SIZE, self.root.get().as_deref());
        let points = if scope == "默认" {
            font_size("richBody")
        } else {
            size.as_u64().unwrap() as f32
        };
        points / window_metrics::ui_scale(&self.settings)
    }

    fn source_font_family(&self, doc: &Document) -> String {
        if Self::source_kind(doc) == settings::WRAP_TEXT {
            return settings::body_font_stack(
                self.preference(settings::BODY_FONT).as_str().unwrap(),
            );
        }
        let family = self.preference(settings::FONT_FAMILY);
        settings::source_font_stack(family.as_str().unwrap())
    }

    fn zen_reading_width(&self, doc: &Document, rich: bool, zoom: f32) -> Points {
        let (family, size) = if rich {
            (
                settings::body_font_stack(self.preference(settings::BODY_FONT).as_str().unwrap()),
                self.rich_body_font_size(),
            )
        } else {
            (self.source_font_family(doc), self.source_font_size())
        };
        let family = nsh_core::css_font_families(&family);
        let size = size * zoom * nsh_core::element::font_scale();
        nsh_core::element::measure_text(&format!("{size}px {family}"), &"0".repeat(68))
    }

    fn tab_display_width(&self) -> u32 {
        self.preference(settings::TAB_DISPLAY_WIDTH)
            .as_u64()
            .unwrap() as u32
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
            && let Some(error) = self.settings.error.get()
        {
            self.notifications.post(
                "theme",
                notifications::Severity::Warning,
                crate::i18n::Message::Resource("shell.themeNotSaved"),
                error,
                None,
            );
        }
    }

    fn new() -> Rc<Self> {
        let settings = Rc::new(settings::Settings::new());
        let language = settings.clone();
        crate::i18n::provide(computed(move || language.ui_language()));
        let s = Rc::new(Self {
            owner: Owner::current(),
            window: current_window(),
            docs: signal(vec![]),
            active: signal(0),
            settings,
            settings_view: Rc::new(settings_view::SettingsView::new()),
            settings_tab: signal(SettingsTab::Closed),
            session: RefCell::new(None),
            recovery_split: RefCell::new(None),
            next: Cell::new(1),
            next_untitled: Cell::new(1),
            closed: RefCell::new(vec![]),
            imports: Default::default(),
            root: signal(None),
            workspace_history: signal(workspace_menu::initial_history()),
            failed_root: signal(None),
            sidebar: signal(true),
            toolbox_open: signal(false),
            sidebar_width: signal(window_metrics::DEFAULT_SIDEBAR_WIDTH),
            compact_drawer: signal(false),
            toolbox_width: signal(None),
            notice: signal(String::new()),
            reading_notice: signal_with(None, SignalEquals::Never),
            notifications: notifications::Center::new(),
            panel: signal(String::new()),
            line_endings_target: Cell::new(None),
            line_endings_cancel: element_ref(),
            goto_line: goto_line::State::new(),
            compare: Rc::new(compare_docs::State::new()),
            results: results::State::new(),
            viewer: viewer::State::new(),
            language_picker: language_picker::State::new(),
            templates: templates::State::new(),
            text_transform: text_transform_panel::State::new(),
            palette_query: signal(String::new()),
            quick_scope: signal(QuickScope::All),
            quick_all_miss: signal(false),
            quick_generation: Cell::new(0),
            link_index_epoch: Cell::new(0),
            link_scans: RefCell::default(),
            quick_focus_origin: RefCell::new(None),
            quick_command: component_ref(),
            quick_composing: signal(false),
            open_title_menu: signal(None),
            title_menu_target: signal(None),
            title_menu_generation: Cell::new(0),
            find_panel: find_panel::State::new(),
            blitz: blitz::Blitz::new(),
            updates: updates::Controller::new(),
            zen: signal(false),
            zen_window: fullscreen_zen::WindowSession::new(),
            source_ref: Cell::new(None),
            modal: Rc::new(Cell::new(false)),
            draft_dialog_host: element_ref(),
            draft_close_focus_epoch: Cell::new(0),
            auto_saving: signal(None),
            saving_explicitly: signal(false),
            save_clock: signal(None),
            last_save_receipt: signal(None),
            split: signal(None),
            shelf_pair: signal(None),
            tab_actions: tab_actions::State::new(),
            files: file_actions::State::new(),
            tab_drag: tab_drag::State::new(),
            handoff_pending: signal(false),
            handoff_resume: RefCell::new(None),
            library_drop: workspace_motion::LibraryDrop::new(),
            settings_pane: signal(None),
            sidebar_focus: signal(false),
            sidebar_host: element_ref(),
            library_launcher: element_ref(),
            folder_search_input: element_ref(),
            folder_replace: sidebar_search::ReplaceController::new(),
            tracked_file_locations: RefCell::new(HashMap::new()),
            checking_file_locations: Cell::new(false),
            polling_contents: Cell::new(false),
            disk_checks: RefCell::default(),
            disk_reads: RefCell::default(),
            closed_file_locations: RefCell::default(),
            writing_modes: writing_modes::State::new(),
            split_down: signal(false),
            preferred_split: signal(false),
            split_share: signal(splitter::EQUAL_SHARE),
            second_active: signal(false),
            expanded: signal(vec![]),
            folder_transitions: signal(vec![]),
            hits: signal(vec![]),
            search_scope: signal(sidebar_search::SearchScope::Folder),
            search_query: signal(String::new()),
            search_origin: signal(None),
            search_flags: signal(SearchFlags::default()),
            search_generation: Cell::new(0),
            search_snapshot: RefCell::default(),
            search_rules: signal(Default::default()),
            search_help: signal(false),
            search_composing: signal(false),
            sidebar_selected: signal(None),
            search_notice: signal(SearchStatus::default()),
            folder_match: signal(None),
            searching: signal(false),
            search_cancel: RefCell::new(None),
            recent: signal(vec![]),
            quick_files: signal(vec![]),
            quick_origin: signal(None),
            limited_scan: RefCell::new(None),
            quick_notice: signal(SearchStatus::default()),
            quick_scanning: signal(false),
            quick_cancel: RefCell::new(None),
            quick_rules: RefCell::new(Default::default()),
            discovery_epoch: signal(0),
            discovery_watch: RefCell::new(None),
        });
        let split_preference = s.clone();
        effect(move || {
            split_preference
                .preferred_split
                .set(split_preference.preference(settings::SPLIT_DIRECTION) == "down");
        });
        let policy = s.clone();
        effect(move || {
            if policy.preference(settings::UPDATE_CHECK_ON_STARTUP) == false {
                untracked(|| policy.updates.cancel_background());
            }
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
        reading::watch_notice(&s);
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
        compare_docs::install(&s);
        language_picker::install(&s);
        templates::install(&s);
        text_transform_panel::install(&s);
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
        let quick = s.clone();
        let policy_owner = s.clone();
        let policy = computed(move || {
            policy_owner.root.get().map(|root| {
                let rules = policy_owner.settings.folder_rules(&root);
                (root, rules)
            })
        });
        effect(move || {
            let scope = policy.get();
            quick.discovery_epoch.get();
            let panel = quick.panel.get();
            let files = panel == "files"
                || (panel == SPOTLIGHT_PANEL
                    && match quick.quick_scope.get() {
                        QuickScope::Files => true,
                        QuickScope::All => {
                            quick.quick_all_miss.get() && !quick.quick_composing.get()
                        }
                        QuickScope::History | QuickScope::Commands => false,
                    });
            untracked(|| {
                let root = scope.as_ref().map(|(p, _)| p.clone());
                let rules = scope.map(|(_, rules)| rules).unwrap_or_default();
                let changed = quick.quick_origin.get_untracked() != root
                    || *quick.quick_rules.borrow() != rules;
                if changed {
                    quick.cancel_quick(false);
                    quick.limited_scan.take();
                    quick.cancel_link_scans(|_| true);
                    quick.quick_files.set(vec![]);
                    quick.quick_notice.set(SearchStatus::default());
                    quick.quick_origin.set(root.clone());
                    quick.quick_rules.replace(rules);
                    quick
                        .discovery_watch
                        .replace(root.as_deref().and_then(directory_watch::Watch::new));
                }
                if files {
                    if changed || !quick.quick_scanning.get_untracked() {
                        quick.resume_quick(root);
                    }
                } else {
                    quick.cancel_quick(false);
                }
                if !is_quick_panel(&panel) {
                    quick.quick_composing.set(false);
                }
            });
        });
        // Tabs also leave through drag handoff and pane changes.
        let files = Rc::downgrade(&s);
        effect(move || {
            let Some(shell) = files.upgrade() else { return };
            let _ = shell.docs.get();
            untracked(|| shell.release_closed_files());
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
            let mut bindings = menus.settings.app_shortcuts();
            // F11 is reserved by NSH's binding parser. Its native accelerator
            // stays the only route, including during a recording.
            if menus.settings_view.recording().is_some() {
                bindings
                    .0
                    .insert(crate::native_menu::ZEN_COMMAND, vec!["f11".into()]);
            }
            crate::native_menu::install(
                &bindings,
                Rc::new(move |id| {
                    if run.settings_view.recording().is_some() {
                        if id == crate::native_menu::ZEN_COMMAND {
                            run.settings_view.record(&run.settings, "f11");
                        }
                        return;
                    }
                    run.run(id)
                }),
                |id| {
                    if menus.settings_view.recording().is_some()
                        && id == crate::native_menu::ZEN_COMMAND
                    {
                        None
                    } else {
                        menus.blocked(id)
                    }
                },
                &menus.writing_mode_checks(),
            );
        });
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
        let escape = s.clone();
        on_key("escape", move |_| escape.handle_escape());
        let source_escape = {
            let escape = s.clone();
            computed(move || {
                escape.viewer.expanded()
                    || escape.zen_source_escape()
                    || (((escape.navigation_drawer_open() && !escape.settings_active())
                        || escape
                            .current()
                            .is_some_and(|doc| outline_panel::visible_drawer(&escape, &doc)))
                        && escape.panel.get().is_empty())
            })
        };
        let escape = s.clone();
        effect(move || {
            if !source_escape.get() || escape.escape_blocked() {
                return;
            }
            let escape = escape.clone();
            // This binding only exists when the editor has no selection or
            // an overlay owns Escape. Consume it before the native fallback
            // can blur the editor, and let the platform suppress its repeat.
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    over_focused: true,
                    ..Default::default()
                },
                move |_| {
                    if source_escape.get() {
                        escape.handle_escape();
                    }
                },
            );
        });
        shortcut_routes::install(&s);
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
        window_metrics::responsive_client_width().unwrap_or_else(|| {
            self.window
                .state()
                .map_or(880.0, |state| state.content_bounds.size.width.0)
        }) / window_metrics::ui_scale(&self.settings)
    }

    fn content_height(&self) -> f32 {
        window_metrics::responsive_client_height().unwrap_or_else(|| {
            self.window
                .state()
                .map_or(600.0, |state| state.content_bounds.size.height.0)
        }) / window_metrics::ui_scale(&self.settings)
    }

    fn title_room(&self) -> f32 {
        self.content_width()
            - self.window.title_bar().right.0 / window_metrics::ui_scale(&self.settings)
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

    fn modern_tabs_second_row(&self) -> bool {
        // Reserve the split affordance even while a document is active.
        let controls = 2.0 * TITLE_WORKSPACE_BUTTON + workbench_chrome::SPLIT_CONTROL_WIDTH + 8.0;
        let tab = metric("tabLimit") * if self.split.get().is_some() { 1.7 } else { 1.0 };
        self.compact_menu()
            || self.title_room()
                - TITLE_ICON_WIDTH
                - self.title_workspace_slot()
                - TITLE_DRAG_MIN
                - controls
                < tab
    }

    fn bookshelf_path_row(&self) -> bool {
        // The title menu can still fit when there is no longer room between
        // the workspace group and the shelf controls for a usable leaf.
        const BOOKSHELF_ACTIONS: f32 =
            2.0 * TITLE_WORKSPACE_BUTTON + workbench_chrome::SPLIT_CONTROL_WIDTH + 4.0;
        const PATH_MIN: f32 = 208.0;
        self.is_bookshelf()
            && (self.compact_menu()
                || self.title_room()
                    - TITLE_ICON_WIDTH
                    - self.title_workspace_slot()
                    - BOOKSHELF_ACTIONS
                    < PATH_MIN)
    }

    fn title_workspace_slot(&self) -> f32 {
        if self.compact_menu() {
            return TITLE_COMPACT_WORKSPACE;
        }
        let width = self.content_width();
        let preferred = if window_metrics::sidebar_is_drawer(width) {
            window_metrics::DEFAULT_SIDEBAR_WIDTH
        } else {
            let effective = window_metrics::sidebar_width(width, self.sidebar_preference(), false);
            if self.inline_sidebar_open() {
                effective.max(TITLE_MIN_INLINE_WORKSPACE)
            } else {
                effective
            }
        };
        let room = self.title_room() - TITLE_ICON_WIDTH - TITLE_DRAG_MIN - 84.0;
        preferred.min(room).max(TITLE_COMPACT_WORKSPACE)
    }

    fn drawer(&self) -> Signal<bool> {
        if window_metrics::sidebar_is_drawer(self.content_width()) {
            self.compact_drawer
        } else {
            self.sidebar
        }
    }

    fn navigation_drawer_open(&self) -> bool {
        !self.zen.get()
            && window_metrics::sidebar_is_drawer(self.content_width())
            && self.drawer().get()
    }

    fn close_navigation_drawer(&self) {
        if self.navigation_drawer_open() {
            workspace_motion::library_transition();
            self.drawer().set(false);
        }
    }

    fn toggle_files(self: &Rc<Self>) {
        if self.toolbox_visible() {
            self.toolbox_open.set(false);
            self.drawer().set(true);
            return;
        }
        if self.panel.get() == "folder" {
            self.close_panel();
            self.drawer().set(true);
        } else {
            self.run("texzi.sidebar.toggle");
        }
    }

    fn toolbox_visible(&self) -> bool {
        self.toolbox_open.get() && !self.zen.get() && !self.settings_active()
    }

    fn toolbox_sidebar_active(&self) -> bool {
        self.toolbox_visible() && self.panel.get() != "folder"
    }

    fn sidebar_preference(&self) -> f32 {
        if self.toolbox_sidebar_active() {
            self.toolbox_width
                .get()
                .unwrap_or_else(|| self.sidebar_width.get())
        } else {
            self.sidebar_width.get()
        }
    }

    fn folder_search_visible(&self) -> bool {
        self.panel.get() == "folder" && !self.zen_window.folder_search_suspended()
    }

    // Match the mount predicates, including panels which temporarily own the rail.
    fn sidebar_actually_visible(&self) -> bool {
        self.folder_search_visible()
            || self.toolbox_visible()
            || (self.drawer().get() && !self.zen.get())
    }

    fn sidebar_action(&self) -> &'static str {
        crate::i18n::text(if self.sidebar_actually_visible() {
            "shell.collapseSidebar"
        } else {
            "shell.expandSidebar"
        })
    }

    fn inline_sidebar_open(&self) -> bool {
        self.folder_search_visible()
            || self.toolbox_visible()
            || (self.sidebar.get() && !self.zen.get())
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
        let checks = self.writing_mode_checks();
        let mut entries = match group {
            Some(group) => crate::native_menu::entries(
                &self.settings.app_shortcuts(),
                group,
                &run,
                &blocked,
                &checks,
            ),
            None => {
                crate::native_menu::groups(&self.settings.app_shortcuts(), &run, &blocked, &checks)
            }
        };
        if group.is_none() && self.compact_menu() {
            use nsh_core::element::desktop::MenuItem;

            let settings = self.clone();
            let files = self.clone();
            let search = self.clone();
            entries.push(MenuItem::separator());
            entries.push(
                MenuItem::new(crate::i18n::text("titlemenu.explorer"))
                    .on_select(move || files.toggle_files()),
            );
            if blocked("texzi.find.inFolder").is_none() {
                entries.push(
                    MenuItem::new(crate::i18n::text("titlemenu.folderSearch"))
                        .on_select(move || search.run("texzi.find.inFolder")),
                );
            }
            entries.push(
                MenuItem::new(crate::i18n::text("common.settings"))
                    .on_select(move || settings.show_settings()),
            );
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
        let untitled_number = path.is_none().then(|| {
            let number = self.next_untitled.get();
            self.next_untitled.set(number + 1);
            number
        });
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
        if let Some(named) = path.get_untracked() {
            self.pin_file_location(id, &named);
        }
        Rc::new(Document {
            id,
            untitled_number: Cell::new(untitled_number),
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
            toolbar_request: Cell::new(None),
            rich_reference,
            controls,
            frontmatter: self.owner.run(frontmatter_card::State::new),
            wrap,
            tab_size: self.owner.run(|| signal(None)),
            retained_scroll: self.owner.run(|| signal(None)),
            source_anchor: Cell::new(None),
            folded_blocks: RefCell::new(None),
            auto_save: self.owner.run(|| Rc::new(auto_save::State::new())),
            pending_mode: self.owner.run(|| signal(None)),
            restoring_rich: Cell::new(false),
            import_complete: Cell::new(false),
            body: self.owner.run(element_ref),
            page_zoom: self.owner.run(workspace_motion::PageZoom::new),
            reading: Default::default(),
            auxiliary: self.owner.run(outline_panel::PaneState::new),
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

    /// Let go of every file that no tab shows any more. Windows blocks a rename
    /// of any folder above an open file, so the last tab to close must release
    /// its handles before it returns, not at the next background check.
    fn release_closed_files(&self) {
        let is_open = |id: &u64| {
            self.docs
                .with_untracked(|docs| docs.iter().any(|doc| doc.id == *id))
        };
        let closed = self.closed.borrow();
        let reopenable = |id: &u64| {
            closed
                .iter()
                .any(|entry| matches!(entry, ClosedTab::Document(doc) if doc.id == *id))
        };
        let mut remembered = self.closed_file_locations.borrow_mut();
        self.tracked_file_locations
            .borrow_mut()
            .retain(|id, entry| {
                if is_open(id) {
                    return true;
                }
                let location = entry.pinned.close(&entry.path);
                if reopenable(id) {
                    remembered.insert(*id, location);
                }
                false
            });
        remembered.retain(|id, _| reopenable(id));
        for (_, check) in self
            .disk_checks
            .borrow_mut()
            .extract_if(|id, _| !is_open(id))
        {
            check.close();
        }
        for (_, reading) in self
            .disk_reads
            .borrow_mut()
            .extract_if(|id, _| !is_open(id))
        {
            reading.revoke();
        }
        self.cancel_link_scans(|id| !is_open(id));
    }

    fn cancel_link_scans(&self, ended: impl Fn(&u64) -> bool) {
        for (_, scan) in self.link_scans.borrow_mut().extract_if(|id, _| ended(id)) {
            if let Some(scan) = scan.upgrade() {
                scan.cancel();
            }
        }
    }

    /// Bind a reopened tab to its file again. Its folder may have been renamed
    /// since it closed. Never recreate the old path or adopt another file.
    fn restore_file_location(self: &Rc<Self>, doc: &Rc<Document>) {
        let Some(old) = doc.path.get() else { return };
        let location = self.closed_file_locations.borrow_mut().remove(&doc.id);
        let path = match location {
            Some(location) => match location.resolve() {
                Some(path) => path,
                None => return,
            },
            None => old.clone(),
        };
        if path != old {
            bookmarks::moved(self, &old, &path);
            self.bind_saved_path(doc, &path);
        }
        self.pin_file_location(doc.id, &path);
    }

    fn pin_file_location(&self, id: u64, path: &Path) {
        let mut locations = self.tracked_file_locations.borrow_mut();
        match file_location::FileLocation::pin(path) {
            Ok(pinned) => {
                locations.insert(
                    id,
                    TrackedFileLocation {
                        path: path.to_owned(),
                        pinned: Arc::new(pinned),
                    },
                );
            }
            Err(_) => {
                locations.remove(&id);
            }
        }
    }

    #[cfg(not(test))]
    fn watch_open_file_locations(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.owner.run(|| {
            set_timeout(std::time::Duration::from_millis(950), move || {
                if let Some(shell) = weak.upgrade() {
                    shell.poll_discovery_changes();
                    shell.check_open_file_locations();
                    shell.poll_external_changes();
                    shell.watch_open_file_locations();
                }
            });
        });
    }

    fn check_open_file_locations(self: &Rc<Self>) {
        if self.checking_file_locations.get()
            || self.handoff_pending.get()
            || self.saving_explicitly.get()
            || self.auto_saving.get().is_some()
            || self.folder_replace.in_progress()
        {
            return;
        }
        self.release_closed_files();
        let inputs: Vec<_> = self
            .tracked_file_locations
            .borrow()
            .iter()
            .map(|(&id, entry)| (id, entry.path.clone(), entry.pinned.clone()))
            .collect();
        if inputs.is_empty() {
            return;
        }
        self.checking_file_locations.set(true);
        let weak = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let found = blocking(move || {
                    inputs
                        .into_iter()
                        .filter_map(|(id, old, pin)| {
                            let new = pin.moved_path(&old).ok().flatten()?;
                            Some((id, old, pin, new))
                        })
                        .collect::<Vec<_>>()
                })
                .await;
                // Recheck after returning to the UI queue. Opening a network
                // path can block, so keep even this last check off the UI thread.
                let found = match found {
                    Ok(mut candidates) if !candidates.is_empty() => {
                        blocking(move || {
                            candidates.retain(|(_, old, pin, new)| {
                                pin.moved_path(old).ok().flatten().as_ref() == Some(new)
                            });
                            candidates
                        })
                        .await
                    }
                    other => other,
                };
                let Some(shell) = weak.upgrade() else { return };
                shell.checking_file_locations.set(false);
                let Ok(found) = found else { return };
                if shell.handoff_pending.get()
                    || shell.saving_explicitly.get()
                    || shell.auto_saving.get().is_some()
                    || shell.folder_replace.in_progress()
                {
                    return;
                }
                let mut changed = false;
                for (id, old, pin, new) in found {
                    let still_original = shell
                        .tracked_file_locations
                        .borrow()
                        .get(&id)
                        .is_some_and(|entry| Arc::ptr_eq(&entry.pinned, &pin));
                    let doc = shell.docs.with(|docs| {
                        docs.iter()
                            .find(|doc| doc.id == id && doc.path.get().as_ref() == Some(&old))
                            .cloned()
                    });
                    if still_original && let Some(doc) = doc {
                        if let Some(large) = &doc.large {
                            large.moved_to(new.clone());
                        }
                        shell.tracked_file_locations.borrow_mut().insert(
                            id,
                            TrackedFileLocation {
                                path: new.clone(),
                                pinned: pin,
                            },
                        );
                        bookmarks::moved(&shell, &old, &new);
                        shell.bind_saved_path(&doc, &new);
                        changed = true;
                    }
                }
                if changed {
                    shell.expanded.update(|_| {});
                    session_recovery::checkpoint(&shell, true);
                }
            });
        });
    }
    fn settings_blocks_command(&self, id: &str) -> bool {
        self.settings_active()
            && document_action(id)
            && !(id == crate::native_menu::ZEN_COMMAND
                && (self.zen.get() || self.zen_window.changing.get()))
    }

    fn blocked(&self, id: &str) -> Option<String> {
        if id == text_transform_panel::FORMAT {
            return text_transform_panel::format_block_reason(self);
        }
        if id == text_transform_panel::COMMAND {
            return text_transform_panel::command_block_reason(self);
        }
        if id == crate::native_menu::OUTLINE_COMMAND && !outline_panel::command_available(self) {
            return Some(crate::i18n::text("shell.openRichMarkdownOrADocumentFirst").into());
        }
        if id == "texzi.view.openPagedPreview" && !large_file::current_page_available(self) {
            return Some(NO_PAGED_PREVIEW.into());
        }
        if id == "texzi.view.toggleFullScreen" && self.zen_window.changing.get() {
            return Some(crate::i18n::text("shell.switchingZenMode").into());
        }
        if id == "texzi.view.toggleFullScreen" && self.zen.get() {
            return Some(crate::i18n::text("shell.exitZenModeFirst").into());
        }
        if ((self.viewer.active.get() || self.viewer.expanded()) && document_action(id))
            || self.settings_blocks_command(id)
        {
            return Some(crate::i18n::text("shell.switchBackToADocumentFirst").into());
        }
        if self.current().is_some_and(|doc| !doc.editable_body_ready())
            && large_file::requires_editable(id)
            && !self
                .current()
                .is_some_and(|doc| doc.large.as_ref().is_some_and(|file| file.page_command(id)))
        {
            return Some(crate::i18n::text("shell.theFullDocumentIsNotAndCopied").into());
        }
        if id == line_endings::COMMAND {
            let doc = match self.current() {
                Some(doc) => doc,
                None => return Some(crate::i18n::text("shell.noActiveDocument").into()),
            };
            if [self.primary(), self.split.get()]
                .into_iter()
                .flatten()
                .any(|view| view.id == doc.id && view.gate.busy())
            {
                return Some(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
            }
        }
        if find_panel::Toggle::command(id).is_some() && !find_panel::is_open(&self.panel.get()) {
            return Some(crate::i18n::text("shell.openFindFirst").into());
        }
        if id == "texzi.editor.toggleWrap"
            && self.current().is_some_and(|doc| doc.source_wrap_limited())
        {
            return Some(crate::i18n::text("shell.wrappingIsTemporarilyOffForIsUnchanged").into());
        }
        if matches!(id, "texzi.markdown.toggleSource" | COPY_MARKDOWN)
            && !self.current().is_some_and(|doc| doc.is_markdown())
        {
            return Some(crate::i18n::text("shell.thisDocumentIsNotInMarkdownMode").into());
        }
        if self.current().is_some_and(|d| d.gate.busy()) {
            return Some(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
        }
        if id == crate::rich_links::OPEN_COMMAND {
            return self.current().map_or_else(
                || Some(crate::i18n::text("shell.noActiveDocument").into()),
                |doc| doc.gate.current_link_block_reason(),
            );
        }
        if matches!(id, "texzi.group.splitRight" | "texzi.group.splitDown")
            && self.split.get().is_some()
        {
            return Some(crate::i18n::text("shell.onlyTwoEditorGroupsAreUnchanged").into());
        }
        if self.routes_rich_command(id) {
            let doc = match self.current() {
                Some(doc) => doc,
                None => return Some(crate::i18n::text("shell.noActiveDocument").into()),
            };
            return crate::rich_commands::availability(&doc.gate, &doc.source, id, true).err();
        }
        (!supported(id))
            .then(|| crate::i18n::text("shell.thisCommandIsUnavailableYourNotChanged").into())
    }
    fn explain(self: &Rc<Self>, title: &str, message: &str) {
        self.notifications.log_error(title);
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
                    .action("ok", crate::i18n::text("shell.ok"))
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
    fn remember(&self, path: &Path) {
        taskbar::opened(path, false);
        self.recent.update(|paths| {
            paths.retain(|old| !old.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
            paths.insert(0, path.to_path_buf());
            paths.truncate(50);
        });
    }
    fn warn_scan_limit(&self, root: PathBuf) {
        self.notifications.post_scoped_warning(
            "quick-scan-limit",
            root,
            crate::i18n::Message::Resource("shell.folderScanLimitReached"),
            crate::i18n::Message::Resource("shell.folderScanLimitReachedSomeWereOmitted"),
        );
    }
    fn cancel_quick(&self, explain: bool) {
        if let Some(cancel) = self.quick_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.quick_scanning.set(false);
        if explain {
            let message = crate::i18n::text("shell.scanCanceledOpenAndRecentRemainAvailable");
            self.quick_notice.set(message.into());
            self.notice.set(message.into());
        }
    }
    fn resume_quick(self: &Rc<Self>, root: Option<PathBuf>) {
        let monitored = self
            .discovery_watch
            .borrow()
            .as_ref()
            .is_some_and(directory_watch::Watch::active);
        let cached = self.limited_scan.borrow().clone();
        if let Some((path, when)) = cached
            && root.as_ref() == Some(&path)
        {
            // Retry only on fresh file demand. A missing/broken watcher
            // must neither pin a stale snapshot nor cause a timed background scan.
            if monitored || when.elapsed() < std::time::Duration::from_secs(30) {
                return;
            }
            self.discovery_watch
                .replace(directory_watch::Watch::new(&path));
            self.start_quick_for(root, "watch-revalidate");
            return;
        }
        let reason = if self.panel.with_untracked(|panel| panel == SPOTLIGHT_PANEL)
            && self.quick_scope.get_untracked() == QuickScope::All
        {
            "all-local-miss"
        } else {
            "file-scope"
        };
        self.start_quick_for(root, reason);
    }
    fn start_quick_for(self: &Rc<Self>, root: Option<PathBuf>, reason: &'static str) {
        self.limited_scan.take();
        self.cancel_quick(false);
        self.quick_files.set(vec![]);
        self.quick_origin.set(root.clone());
        let Some(root) = root else {
            self.quick_notice
                .set(crate::i18n::text("shell.noFolderOpenSearchOpenThisSession").into());
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        *self.quick_cancel.borrow_mut() = Some(cancel.clone());
        self.quick_scanning.set(true);
        self.quick_notice
            .set(crate::i18n::text("shell.scanningThisFolderOpenAndAlreadyAvailable").into());
        let worker_root = root.clone();
        let worker_cancel = cancel.clone();
        let rules = self.settings.folder_rules(&root);
        let Some(policy) = rules.compile() else {
            self.cancel_quick(false);
            self.quick_notice
                .set(crate::i18n::text("folders.invalid").into());
            return;
        };
        let limits = policy.limits;
        let registration = self.watch_registration();
        let shell = self.clone();
        spawn(async move {
            let monitored = registration.await;
            if worker_cancel.load(Ordering::Acquire) {
                return;
            }
            let reason = if monitored {
                reason
            } else {
                "watch-unavailable"
            };
            let result = blocking(move || {
                crate::quick_open::discover(&worker_root, &policy, &worker_cancel, reason)
            })
            .await
            .map_err(|e| e.to_string());
            if shell.settings.folder_rules(&root) == rules {
                shell.finish_quick_scan(root, &cancel, limits, result);
            }
        });
    }

    fn finish_quick_scan(
        &self,
        root: PathBuf,
        cancel: &Arc<AtomicBool>,
        limits: crate::quick_open::ScanLimits,
        result: Result<crate::quick_open::ScanReport, String>,
    ) {
        let current = self
            .quick_cancel
            .borrow()
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, cancel));
        if !current
            || self
                .root
                .with_untracked(|active_root| active_root.as_ref() != Some(&root))
            || !quick_lists_files(&self.panel.get())
        {
            return;
        }
        self.quick_scanning.set(false);
        match result {
            Ok(report) => {
                if let Some(error) = report.errors.first() {
                    self.notice
                        .set(crate::i18n::format("shell.scanError", &[("error", &error)]));
                }
                if !report.cancelled && report.errors.is_empty() {
                    self.limited_scan
                        .replace(Some((root.clone(), std::time::Instant::now())));
                }
                if report.limited && !report.cancelled {
                    self.warn_scan_limit(root);
                }
                self.quick_notice.set(SearchStatus::quick(&report, limits));
                self.quick_files.set(report.files);
            }
            Err(error) => {
                let message = crate::i18n::format("shell.scanFailed", &[("error", &error)]);
                self.quick_notice.set(message.clone().into());
                self.notice.set(message);
            }
        }
    }
    fn open(self: &Rc<Self>, path: &Path) {
        let path = match path.canonicalize() {
            Ok(p) => p,
            Err(e) => {
                self.explain(crate::i18n::text("shell.cannotOpenFile"), &e.to_string());
                return;
            }
        };
        if let Err(error) = self.open_canonical_file(path) {
            self.explain(crate::i18n::text("shell.readFailed"), &error);
        } else {
            self.close_navigation_drawer();
        }
    }

    fn open_canonical_file(self: &Rc<Self>, path: PathBuf) -> Result<(), String> {
        if viewer::supports(&path) {
            viewer::open(self, path);
            return Ok(());
        }
        self.open_canonical_with_view(path, None).map(|_| ())
    }

    fn open_canonical_with_view(
        self: &Rc<Self>,
        path: PathBuf,
        restored_view: Option<session_recovery::EditorView>,
    ) -> Result<Rc<Document>, String> {
        self.open_canonical(path, restored_view, false)
    }

    fn open_canonical(
        self: &Rc<Self>,
        path: PathBuf,
        restored_view: Option<session_recovery::EditorView>,
        defer_restored_rich: bool,
    ) -> Result<Rc<Document>, String> {
        self.open_with_encoding_hint(path, restored_view, defer_restored_rich, None)
    }
    fn open_with_encoding_hint(
        self: &Rc<Self>,
        path: PathBuf,
        restored_view: Option<session_recovery::EditorView>,
        defer_restored_rich: bool,
        encoding: Option<texzi_document::files::Encoding>,
    ) -> Result<Rc<Document>, String> {
        if self.folder_replace.reserves(&path, None) || self.handoff_pending.get() {
            return Err(crate::i18n::text("shell.waitForReplacementUndoOrThisFile").into());
        }
        let opened = save_status::opened_document(self, &path).or_else(|| {
            let destination = file_location::FileLocation::pin(&path).ok()?;
            let tracked = self.tracked_file_locations.borrow();
            self.docs.with(|docs| {
                docs.iter()
                    .find(|doc| {
                        tracked
                            .get(&doc.id)
                            .is_some_and(|entry| entry.pinned.same_directory_entry(&destination))
                    })
                    .cloned()
            })
        });
        if let Some(doc) = opened {
            if texzi_document::files::paged::FileSource::open(&path)
                .is_ok_and(|file| self.folder_replace.reserves(&path, Some(&file)))
            {
                return Err(crate::i18n::text("shell.waitForCrossFileReplacementThisFile").into());
            }
            self.remember(&path);
            if !self.focus_open_document(doc.id) {
                return Err(crate::i18n::text("shell.thisWindowCannotSwitchTabsRightNow").into());
            }
            return Ok(doc);
        }
        let file =
            texzi_document::files::paged::FileSource::open(&path).map_err(|e| e.to_string())?;
        if self.folder_replace.reserves(&path, Some(&file)) {
            return Err(crate::i18n::text("shell.waitForCrossFileReplacementThisFile").into());
        }
        if file.len >= LARGE_BYTES
            || large_file::pages::has_record(&path)
            || restored_view.is_some()
                && session_recovery::restoring_archived_original(self, self.next.get(), &path)
        {
            return Ok(self.open_large(path, Arc::new(file), None, restored_view, None));
        }
        let prepared = match crate::editor_owner::PreparedFile::from_source(
            &file,
            LARGE_BYTES - 1,
            &AtomicBool::new(false),
            encoding,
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
        let defer_rich = defer_restored_rich
            && restored_view
                .as_ref()
                .is_some_and(session_recovery::EditorView::can_defer_rich)
            && self.initial_markdown_rich(Some(&path), source.disk_len(), Some(true));
        self.remember(&path);
        let doc = self.add_with_mode(
            source,
            Some(path),
            restored_view.as_ref().map(|view| view.rich && !defer_rich),
        );
        if let Some(view) = restored_view {
            if defer_rich {
                view.restore_in_mode(&doc, true);
                doc.restoring_rich.set(true);
                doc.pending_mode.set(Some(true));
            } else {
                view.restore_view(&doc);
            }
        }
        Ok(doc)
    }
    fn open_folder(self: &Rc<Self>, path: &Path) {
        match resolve_workspace_root(path) {
            Ok(path) => self.show_folder(path),
            Err(error) => self.explain(
                crate::i18n::text("shell.cannotOpenFolder"),
                &error.to_string(),
            ),
        }
    }

    fn show_folder(&self, path: PathBuf) {
        self.limited_scan.take();
        self.failed_root.set(None);
        taskbar::opened(&path, true);
        workspace_menu::remember(self, &path);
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

    fn close_workspace(self: &Rc<Self>) {
        let previous_root = self.root.get();
        self.root.set(None);
        self.failed_root.set(None);
        let shell = Rc::downgrade(self);
        let reopen = previous_root.map(|path| {
            notifications::Action::new(
                crate::i18n::Message::Resource("shell.reopenFolder"),
                move || {
                    if let Some(shell) = shell.upgrade()
                        && shell.root.get().is_none()
                        && shell.failed_root.get().is_none()
                    {
                        shell.load_window_workspace(&path, false);
                    }
                },
            )
        });
        self.notifications.post(
            "workspace-close",
            notifications::Severity::Info,
            crate::i18n::Message::Resource("shell.folderClosed"),
            crate::i18n::Message::Resource("shell.openTabsAreUnchanged"),
            reopen,
        );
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
            self.notifications.post(
                "startup-targets",
                notifications::Severity::Error,
                crate::i18n::Message::Resource("shell.someLaunchTargetsCouldNotOrLocated"),
                failures.join("\n"),
                None,
            );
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

    fn open_dropped(self: &Rc<Self>, uris: &[String]) -> workspace_motion::DropOutcome {
        if let Some(reason) = workspace_motion::drop_blocker(self) {
            if self.panel_composing() || self.current().is_some_and(|doc| doc.gate.busy()) {
                self.notice.set(reason.into());
            }
            return workspace_motion::DropOutcome::refused(reason);
        }
        let outcome = workspace_motion::DropPlan::inspect(uris).open(
            |path| self.open_canonical_file(path),
            |root| self.show_folder(root),
        );
        if !outcome.failures.is_empty() {
            self.explain(
                crate::i18n::text("shell.someDroppedItemsCouldNotBeOpened"),
                &outcome.failures.join("\n"),
            );
        }
        outcome
    }

    fn pick(self: &Rc<Self>, folder: bool) {
        let s = self.clone();
        await_shell_modal(
            &self.owner,
            self.modal.clone(),
            || {
                let request = if folder {
                    OpenDialog::folders()
                } else {
                    OpenDialog::files().multiple(true)
                };
                #[cfg(not(test))]
                {
                    nsh_platform_windows::pick_workbench_paths(&self.draft_dialog_host, request)
                }
                #[cfg(test)]
                {
                    pick_paths(request)
                }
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
                Ok(None) => s
                    .notice
                    .set(crate::i18n::text("shell.openCanceledDocumentUnchanged").into()),
                Err(e) => s.explain(
                    crate::i18n::text("shell.nativeOpenRequestFailed"),
                    &crate::i18n::format("shell.openFailure", &[("e", &e)]),
                ),
            },
        );
    }
    fn save(self: &Rc<Self>, all: bool, save_as: bool) {
        if self.saving_explicitly.get() {
            return;
        }
        if !all
            && let Some(doc) = self.current()
            && let Some(file) = &doc.large
            && file.editing_pages()
        {
            file.save_current_page(self, save_as);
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
            self.notice
                .set(crate::i18n::text("shell.noDocumentToSave").into());
            return;
        }
        if targets.iter().any(|doc| doc.gate.busy())
            || self.split.get().is_some_and(|split| {
                split.gate.busy() && targets.iter().any(|doc| doc.id == split.id)
            })
        {
            self.notice
                .set(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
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
                    shell.explain(crate::i18n::text("saveoverwrite.saveFailed"), &error);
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
                return Err(crate::i18n::text("shell.cannotSaveReadOnlyPagesStillLoading").into());
            }
            let original = doc.path.get();
            let mut choose_path = save_as || original.is_none();
            let mut use_utf8 = false;
            let mut destination = original.clone();
            let mut alias = None;
            let mut overwrite = None;
            let mut compared = None;
            loop {
                if choose_path {
                    let dialog = save_path_dialog(original.as_deref(), save_as);
                    destination = self
                        .save_dialog(|| save_overwrite::pick(&self.draft_dialog_host, dialog))
                        .await?;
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
                    overwrite = None;
                    if alias.is_none() && original.as_deref() != Some(selected) {
                        let candidate = selected.to_owned();
                        let target = blocking(move || {
                            texzi_document::files::save::ExistingSaveTarget::pin(&candidate)
                        })
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())?;
                        if let Some(target) = target {
                            if !self
                                .save_dialog(|| {
                                    save_overwrite::ask(
                                        &self.draft_dialog_host,
                                        selected.display().to_string(),
                                    )
                                })
                                .await?
                            {
                                self.show_cancelled_save(saved);
                                return Ok(());
                            }
                            overwrite = Some(Arc::new(target));
                        }
                    }
                    choose_path = false;
                }
                let path = destination.as_ref().unwrap();
                if self.folder_replace.reserves(path, None)
                    || texzi_document::files::paged::FileSource::open(path)
                        .is_ok_and(|file| self.folder_replace.reserves(path, Some(&file)))
                {
                    return Err(
                        crate::i18n::text("shell.waitForCrossFileReplacementBeforeSaving").into(),
                    );
                }
                let replace = original.as_deref() == Some(path.as_path());
                let pending_notice =
                    crate::i18n::format("document.saving", &[("name", &doc.name())]);
                self.notice.set(pending_notice.clone());
                let result = if let Some((identity, bytes)) = compared.take() {
                    doc.source
                        .save_compared(path.clone(), identity, bytes, use_utf8)
                        .await
                } else {
                    match (&alias, &overwrite) {
                        (Some(proof), _) => {
                            doc.source
                                .save_original_alias(path.clone(), proof.clone(), use_utf8)
                                .await
                        }
                        (_, Some(target)) => {
                            doc.source
                                .save_confirmed_overwrite(
                                    path.clone(),
                                    target.clone(),
                                    original.clone(),
                                    use_utf8,
                                )
                                .await
                        }
                        (None, None) => doc.source.save_file(path.clone(), replace, use_utf8).await,
                    }
                };
                // The write has ended even when conflict resolution opens
                // another dialog or replaces this view with the disk version.
                if self.notice.with(|notice| *notice == pending_notice) {
                    self.notice.set(String::new());
                }
                match result {
                    Ok(completion) => {
                        let path = completion.shared_destination.as_deref().unwrap_or(path);
                        self.remember(path);
                        self.bind_saved_path(&doc, path);
                        doc.auto_save.after_explicit_save();
                        session_recovery::saved(self, &doc);
                        saved += 1;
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
                        self.notifications
                            .log_error(crate::i18n::text("saveoverwrite.saveFailed"));
                        let conflict = if replace && alias.is_none() && overwrite.is_none() {
                            external_change::comparison(&doc, path).await
                        } else {
                            None
                        };
                        let answer = self
                            .save_dialog(|| {
                                save_overwrite::failure(
                                    &self.draft_dialog_host,
                                    message,
                                    conflict.as_ref().map(|_| path.as_path()),
                                )
                            })
                            .await?;
                        match answer.as_deref() {
                            Some("retry") => {}
                            Some("save-as") => choose_path = true,
                            Some(action @ ("compare" | "reload" | "overwrite")) => {
                                let Some(change) = conflict else {
                                    return Ok(());
                                };
                                match self.resolve_external(&doc, path, change, action).await? {
                                    external_change::Choice::Reloaded => break,
                                    external_change::Choice::Overwrite(id, bytes) => {
                                        compared = Some((id, bytes))
                                    }
                                    external_change::Choice::Cancel => {
                                        self.show_cancelled_save(saved);
                                        return Ok(());
                                    }
                                }
                            }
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
                    .title(crate::i18n::text(
                        "shell.someCharactersCannotBeSavedThisEncoding",
                    ))
                    .action("utf8", crate::i18n::text("shell.saveAsUtf8"))
                    .cancel("cancel", crate::i18n::text("common.cancel"))
                    .close_on_escape(true)
                    .show()
            })
            .await?;
        Ok(answer.action.as_deref() == Some("utf8"))
    }
    fn show_cancelled_save(self: &Rc<Self>, saved: usize) {
        self.restore_editor_focus();
        self.notice.set(if saved == 0 {
            crate::i18n::text("shell.saveCanceled").into()
        } else {
            crate::i18n::format("shell.saveCancelled", &[("saved", &saved)])
        });
    }
    fn record_save(&self, doc: &Document, path: &Path, revision: Option<u64>, newer_edits: bool) {
        bookmarks::saved(self, doc, path);
        self.pin_file_location(doc.id, path);
        save_status::show_clock(self, doc.id);
        self.last_save_receipt.set(Some(save_status::SaveReceipt {
            doc_id: doc.id,
            saved_path: path.to_owned(),
            saved_revision: revision,
            newer_edits_at_completion: newer_edits,
        }));
    }
    fn close_window(self: &Rc<Self>) {
        // Only an unresolved handoff explicitly deferred by the user installs this.
        let resume = self.handoff_resume.borrow_mut().take();
        if let Some(resume) = resume {
            let _ = resume.send(());
            return;
        }
        if self.modal.get() || self.handoff_pending.get() {
            return;
        }
        if self.folder_replace.in_progress() {
            self.notice
                .set(crate::i18n::text("shell.waitForCrossFileReplacementTheWindow").into());
            return;
        }
        if self.saving_explicitly.get() {
            self.notice
                .set(crate::i18n::text("shell.waitForSavingToFinishTheWindow").into());
            return;
        }
        if self.auto_saving.get().is_some() {
            self.notice
                .set(crate::i18n::text("shell.waitForAutoSaveToTheWindow").into());
            return;
        }
        if self.updates.handle_close(self) {
            return;
        }
        if let Some(doc) = self.docs.with(|ds| {
            ds.iter()
                .find(|doc| doc.large.as_ref().is_some_and(|file| file.page_dirty()))
                .cloned()
        }) {
            self.confirm_paged_close(doc, true);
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
                .title(crate::i18n::text(
                    "draftclose.keepUnsavedChangesBeforeClosing",
                ))
                .description(crate::i18n::format(
                    "dialog.keepDrafts",
                    &[("files", &dirty.join("、"))],
                ))
                .cancel("continue", crate::i18n::text("draftclose.keepEditing"))
                .destructive("discard", crate::i18n::text("draftclose.discardAndClose"))
                .action(
                    "keep-drafts",
                    crate::i18n::text("draftclose.keepDraftAndClose"),
                )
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
                            s.notice.set(crate::i18n::format(
                                "shell.closeFailed",
                                &[("error", &error)],
                            ));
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
                    .title(crate::i18n::text(
                        "draftclose.keepUnsavedChangesBeforeClosing",
                    ))
                    .description(crate::i18n::format(
                        "dialog.loseChanges",
                        &[("files", &dirty.join("、"))],
                    ))
                    .cancel("cancel", crate::i18n::text("draftclose.keepEditing"))
                    .destructive("discard", crate::i18n::text("draftclose.discardAndClose"))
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
        self.notice
            .set(crate::i18n::text("shell.keepingDraft").into());
        self.owner.run(|| {
            spawn(async move {
                let result = session_recovery::finish_retaining_drafts(&shell).await;
                shell.modal.set(false);
                match result {
                    Ok(()) => shell.window.close(),
                    Err(error) => {
                        shell.notice.set(crate::i18n::format(
                            "shell.draftFailed",
                            &[("error", &error)],
                        ));
                        shell.restore_editor_focus();
                    }
                }
            })
        });
    }
    fn finish_close(self: &Rc<Self>, discard_dirty: bool) {
        match session_recovery::finish(self, discard_dirty) {
            Ok(()) => self.window.close(),
            Err(error) if discard_dirty => self.explain(
                crate::i18n::text("shell.cannotUpdateRecoveryRecord"),
                &error.to_string(),
            ),
            Err(error) => {
                log::warn!("关闭时未能写入会话记录：{error}");
                self.window.close();
            }
        }
    }
    fn request_close_target(self: &Rc<Self>, target: tab_actions::Target) {
        use tab_actions::Target;
        if self.modal.get() || self.saving_explicitly.get() || self.tab_actions.locked(target) {
            tab_actions::close_finished(self, target, false);
            return;
        }
        match target {
            Target::Document(id) => self.close_tab(id),
            Target::Secondary(id) => {
                let live = self
                    .split
                    .get()
                    .is_some_and(|doc| doc.id == id && !doc.gate.busy());
                if live {
                    self.leave_second_group();
                    self.restore_editor_focus();
                }
                tab_actions::close_finished(self, target, live);
            }
            Target::Settings => {
                self.dismiss_settings(true);
                tab_actions::close_finished(self, target, true);
            }
        }
    }

    fn close_tab(self: &Rc<Self>, id: u64) {
        let target = tab_actions::Target::Document(id);
        if self.modal.get() {
            tab_actions::close_finished(self, target, false);
            return;
        }
        if self.saving_explicitly.get() {
            self.notice
                .set(crate::i18n::text("shell.waitForSavingToFinishTheTab").into());
            tab_actions::close_finished(self, target, false);
            return;
        }
        if self.auto_saving.get() == Some(id) {
            self.notice
                .set(crate::i18n::text("shell.waitForAutoSaveToThisTab").into());
            tab_actions::close_finished(self, target, false);
            return;
        }
        let Some(doc) = self.docs.with(|ds| ds.iter().find(|d| d.id == id).cloned()) else {
            tab_actions::close_finished(self, target, true);
            return;
        };
        if doc.gate.busy() {
            self.notice
                .set(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
            tab_actions::close_finished(self, target, false);
            return;
        }
        if let Some(second) = self.split.get().filter(|d| d.id == id) {
            session_recovery::keep_scroll(&second);
            self.docs.update(|ds| {
                if let Some(d) = ds.iter_mut().find(|d| d.id == id) {
                    *d = second;
                }
            });
            self.split.set(None);
            self.shelf_pair.set(None);
            self.second_active.set(false);
            self.active.set(id);
            tab_actions::close_finished(self, target, true);
            return;
        }
        if doc.needs_close_confirmation() {
            if doc.large.as_ref().is_some_and(|file| file.page_dirty()) {
                self.confirm_paged_close(doc, false);
                return;
            }
            if doc.large.is_some() || doc.source.is_recovered_draft() {
                self.confirm_recovered_close(doc);
                return;
            }
            self.confirm_unsaved_tab_close(doc);
        } else {
            self.remove(id);
            session_recovery::checkpoint(self, true);
            tab_actions::close_finished(self, target, true);
        }
    }

    fn reopen_closed_tab(self: &Rc<Self>) {
        let closed = self.closed.borrow_mut().pop();
        let named_path = match &closed {
            Some(ClosedTab::Document(doc)) => doc.path.get(),
            Some(ClosedTab::File(path)) => Some(path.clone()),
            None => None,
        };
        if let Some(path) = &named_path
            && (self.folder_replace.reserves(path, None)
                || texzi_document::files::paged::FileSource::open(path)
                    .is_ok_and(|file| self.folder_replace.reserves(path, Some(&file))))
        {
            if let Some(closed) = closed {
                self.closed.borrow_mut().push(closed);
            }
            self.notice
                .set(crate::i18n::text("shell.waitForCrossFileReplacementThisFileLabel").into());
            return;
        }
        match closed {
            Some(ClosedTab::Document(doc)) => {
                if let Some(path) = named_path
                    && !doc.needs_close_confirmation()
                    && self.folder_replace.was_written(&path)
                {
                    let view = session_recovery::EditorView::capture(&doc);
                    let opened = path
                        .canonicalize()
                        .map_err(|error| error.to_string())
                        .and_then(|path| self.open_canonical_with_view(path, Some(view)));
                    if let Err(error) = opened {
                        self.closed.borrow_mut().push(ClosedTab::Document(doc));
                        self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
                    }
                    return;
                }
                // Save As can bind a plain-text path just before the tab closes.
                // The retained editor can reconcile its selection before mounting.
                doc.language_mode
                    .set(source_highlight::LanguageMode::Automatic);
                if !doc.is_markdown() && doc.displayed_rich() {
                    doc.gate.to_source();
                }
                let id = doc.id;
                self.docs.update(|docs| docs.push(doc.clone()));
                self.restore_file_location(&doc);
                self.activate_primary(id);
                self.restore_editor_focus();
            }
            Some(ClosedTab::File(path)) => {
                let result = path
                    .canonicalize()
                    .map_err(|error| error.to_string())
                    .and_then(|path| self.open_canonical_file(path));
                if let Err(error) = result {
                    self.closed.borrow_mut().push(ClosedTab::File(path));
                    self.explain(crate::i18n::text("shell.cannotReopenFile"), &error);
                }
            }
            None => self
                .notice
                .set(crate::i18n::text("shell.noClosedTabs").into()),
        }
    }

    fn remove(&self, id: u64) {
        self.remove_tab(id, CloseHistory::Remember);
    }
    fn remove_tab(&self, id: u64, history: CloseHistory) {
        if self
            .recovery_split
            .borrow()
            .as_ref()
            .is_some_and(|(_, split)| split.id == id)
        {
            self.recovery_split.borrow_mut().take();
        }
        if self.split.with(|d| d.as_ref().is_some_and(|d| d.id == id))
            || self.shelf_pair.get().is_some_and(|pair| pair.primary == id)
        {
            self.split.set(None);
            self.shelf_pair.set(None);
            self.second_active.set(false);
        }
        self.docs.update(|ds| {
            if let Some(at) = ds.iter().position(|d| d.id == id) {
                let doc = ds.remove(at);
                if let Some(large) = &doc.large {
                    large.close();
                }
                let reopen = match history {
                    CloseHistory::Remember => {
                        let reopen_from_disk = doc.large.is_some()
                            || (doc.source.disk_len() >= LARGE_BYTES
                                && !doc.source.is_dirty().unwrap_or(true));
                        Some(match doc.path.get().filter(|_| reopen_from_disk) {
                            Some(path) => ClosedTab::File(path),
                            None => ClosedTab::Document(doc),
                        })
                    }
                    CloseHistory::SavedCopy(path) => Some(ClosedTab::File(path)),
                    CloseHistory::Forget => None,
                };
                if let Some(tab) = reopen {
                    self.closed.borrow_mut().push(tab);
                }
            }
        });
        self.release_closed_files();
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
    fn rich_selection_command(
        self: &Rc<Self>,
        doc: Rc<Document>,
        command: EditorCommand,
    ) -> Result<(), String> {
        use nsh_base::rich_editor::state::{KeyEvent, TransactionOrigin};

        let stale = crate::i18n::text("spotlight.selectionTargetChanged");
        if !self.panel.with(String::is_empty)
            || doc.controls.open()
            || !doc.editable_body_ready()
            || doc.pending_mode.get().is_some()
            || doc.gate.capture_focus_selection().is_none()
        {
            return Err(stale.into());
        }
        let view = doc.rich_reference.api::<RichEditorApi>().ok_or(stale)?;
        if command == EditorCommand::SelectAll {
            // Use Ctrl+A's installed plugin chain, including table and block stops.
            let session = doc.gate.visible_session().ok_or(stale)?;
            let state = session.state();
            let mut key = KeyEvent::new("a");
            key.ctrl = true;
            key.mod_key = true;
            let mut made = None;
            if !state
                .plugins()
                .iter()
                .any(|plugin| plugin.handle_key_down(&state, &key, &mut |tr| made = Some(tr)))
            {
                return Err(stale.into());
            }
            if let Some(mut tr) = made {
                if tr.doc_changed() {
                    return Err(stale.into());
                }
                tr.set_origin(TransactionOrigin::User);
                doc.gate.status.set(String::new());
                session.dispatch(tr).map_err(|e| e.to_string())?;
                let status = doc.gate.status.get();
                if !status.is_empty() {
                    return Err(status);
                }
            }
            view.focus();
            return Ok(());
        }

        let top = doc.viewport_caret_top();
        let anchor = if top.is_none() {
            view.visible_document_range().and_then(|range| {
                doc.gate
                    .find_source_position(range.start.midpoint(range.end))
            })
        } else {
            None
        };
        let source = doc.source.snapshot()?;
        let folded = view.collapsed_block_positions();
        doc.gate.to_source();
        if doc.displayed_rich() {
            return Err(doc.gate.status.get());
        }
        *doc.folded_blocks.borrow_mut() = Some((source.revision, folded));
        doc.retained_scroll.set(None);
        let selection = doc.gate.capture_focus_selection().ok_or(stale)?;
        let anchor = anchor.map(|byte| find_panel::source_position(&source.rope, byte));
        let shell = Rc::downgrade(self);
        let epoch = self.goto_line.focus_epoch();
        // Run the original editor command only on the newly mounted source view.
        spawn(async move {
            let _ = next_frame().await;
            let Some(shell) = shell.upgrade() else { return };
            if !shell.current().is_some_and(|d| Rc::ptr_eq(&d, &doc))
                || (shell.goto_line.focus_epoch() != epoch
                    && doc.editing_focus.get() != Some(false))
                || shell.modal.get()
                || shell.settings_active()
                || shell.handoff_pending.get()
                || !shell.panel.with(String::is_empty)
                || shell.open_title_menu.with(Option::is_some)
                || doc.controls.open()
                || doc.pending_mode.get().is_some()
                || doc.gate.capture_focus_selection().as_ref() != Some(&selection)
            {
                return;
            }
            if let Some(api) = doc.reference.api::<EditorApi>() {
                api.run(EditorCommand::SelectLine);
                if let Some(anchor) = anchor {
                    api.reveal_position(anchor, true);
                } else {
                    api.reveal_primary_caret(top);
                }
                api.focus();
            } else {
                shell
                    .notice
                    .set(crate::i18n::text("shell.sourceEditorIsNotReady").into());
            }
        });
        Ok(())
    }

    fn source_action(self: &Rc<Self>, command: EditorCommand) -> Result<(), String> {
        let doc = self
            .current()
            .ok_or(crate::i18n::text("shell.noActiveDocument"))?;
        if let Some(file) = &doc.large
            && file.editing_pages()
        {
            return file.page_action(command, &doc);
        }
        if doc.displayed_rich()
            && matches!(
                command,
                EditorCommand::SelectLine | EditorCommand::SelectAll
            )
        {
            return self.rich_selection_command(doc, command);
        }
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
                    .set(crate::i18n::text("shell.switchedToPlainTextWithUndoHistory").into());
            }
            return result;
        }
        if doc.gate.rich_mode.get() {
            return Err(crate::i18n::text("shell.switchToPlainTextFirstWerePreserved").into());
        }
        let api = doc
            .reference
            .api::<EditorApi>()
            .ok_or(crate::i18n::text("shell.sourceEditorIsNotReady"))?;
        api.run(command);
        api.focus();
        Ok(())
    }
    fn split_editor(self: &Rc<Self>, down: bool) {
        if self.split.get().is_some() || self.settings_pane.get().is_some() {
            self.notice
                .set(crate::i18n::text("shell.onlyTwoGroupsAreSupportedIsUnchanged").into());
            return;
        }
        let Some(doc) = self.current() else {
            return;
        };
        // The projection belongs to the retiring rich view. Capture the
        // model location before to_source transfers the selection.
        let remount = doc.displayed_rich() || self.split_down.get_untracked() != down;
        let location = reading::SplitLocation::capture(&doc);
        if doc.gate.rich_mode.get() {
            doc.gate.to_source();
            if doc.gate.rich_mode.get() {
                self.notice.set(doc.gate.status.get());
                return;
            }
        }
        if let Some(second) = self.mount_split(&doc, down) {
            if let Some(location) = location {
                if remount || self.source_wrap(&doc) {
                    location.queue(&doc, &second, !remount);
                }
                location.queue(&second, &second, false);
            }
            self.recovery_split.borrow_mut().take();
            self.second_active.set(true);
            self.notice.set(SAME_DOCUMENT_SPLIT_NOTICE.into());
        }
    }

    fn request_tab_split(self: &Rc<Self>, target: tab_actions::Target, edge: tab_drag::Edge) {
        use tab_actions::Target;
        if self.split.get().is_some()
            || self.settings_pane.get().is_some()
            || tab_actions::interactions_blocked(self)
        {
            return;
        }
        if target == Target::Settings && self.settings_tab.get() != SettingsTab::Closed {
            self.settings_pane.set(Some(edge));
            self.viewer.deactivate(self);
            self.results.active.set(None);
            self.settings_tab.set(SettingsTab::Active);
            self.restore_editor_focus();
            return;
        }
        let Target::Document(id) = target else {
            return;
        };
        let Some(document) = self
            .docs
            .with(|docs| docs.iter().find(|doc| doc.id == id).cloned())
        else {
            return;
        };
        let Some(active) = self.primary() else {
            return;
        };
        if !document.editable_body_ready()
            || !active.editable_body_ready()
            || document.gate.busy()
            || active.gate.busy()
        {
            self.notice
                .set(crate::i18n::text("shell.thisTabCannotBeSplitRightNow").into());
            return;
        }
        if id == active.id {
            self.split_editor(edge.down());
            if edge.first() && self.visible_split().is_some() {
                self.focus_group(1);
            }
            return;
        }
        session_recovery::keep_scroll(&document);
        session_recovery::keep_scroll(&active);
        let (first, second) = if edge.first() {
            (document, active)
        } else {
            (active, document)
        };
        self.activate_primary(first.id);
        self.split_share.set(splitter::EQUAL_SHARE);
        self.split_down.set(edge.down());
        self.shelf_pair.set(Some(split_tabs::ShelfPair::new(
            first.id,
            second.id,
            !edge.first(),
        )));
        self.split.set(Some(second));
        self.focus_group(if edge.first() { 1 } else { 2 });
        self.restore_editor_focus();
        session_recovery::checkpoint(self, true);
    }

    fn mount_split(self: &Rc<Self>, doc: &Rc<Document>, down: bool) -> Option<Rc<Document>> {
        if !doc.editable_body_ready() || self.split.get().is_some() {
            return None;
        }
        let second = match self.secondary_document_view(doc) {
            Ok(second) => second,
            Err(e) => {
                self.explain(crate::i18n::text("shell.cannotSplit"), &e);
                return None;
            }
        };
        if self.split_down.get_untracked() != down
            && let Some(primary) = self.primary()
        {
            session_recovery::keep_scroll(&primary);
        }
        self.split_share.set(splitter::EQUAL_SHARE);
        self.split.set(Some(second.clone()));
        self.shelf_pair.set(Some(split_tabs::ShelfPair::new(
            self.active.get(),
            second.id,
            false,
        )));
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
            reading: Default::default(),
            id: doc.id,
            untitled_number: Cell::new(doc.untitled_number.get()),
            path: doc.path,
            language_mode: doc.language_mode,
            source,
            gate,
            large: None,
            reference,
            source_editor_laid_out: signal(false),
            editing_focus: signal(None),
            toolbar_request: Cell::new(None),
            rich_reference,
            controls,
            frontmatter: frontmatter_card::State::new(),
            wrap,
            tab_size: doc.tab_size,
            retained_scroll: signal(None),
            source_anchor: Cell::new(None),
            folded_blocks: RefCell::new(None),
            auto_save: doc.auto_save.clone(),
            pending_mode: signal(None),
            restoring_rich: Cell::new(false),
            import_complete: Cell::new(doc.import_complete.get()),
            body: element_ref(),
            page_zoom: workspace_motion::PageZoom::new(),
            auxiliary: outline_panel::PaneState::new(),
        }))
    }
    fn focus_group(&self, index: u8) {
        if index > 2 {
            self.notice.set(crate::i18n::format(
                "shell.missingGroup",
                &[("index", &index)],
            ));
            return;
        }
        if index == 2 && self.visible_split().is_none() {
            self.notice
                .set(crate::i18n::text("shell.group2DoesNotExistWasCreated").into());
            return;
        }
        let next = if index == 2 {
            self.visible_split()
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
        if self.viewer.active.get() {
            self.viewer.focus.focus();
        } else if self.results.active.get().is_some() {
            self.results.focus();
        } else if self.settings_active() {
            self.settings_view.focus();
        } else {
            self.focus_group(if self.second_active.get() { 2 } else { 1 });
        }
    }
    fn restore_editor_focus(self: &Rc<Self>) {
        self.focus_active_page();
        // Retry for a remounted editor only while the same page still owns
        // the request. A panel opened in this frame has its own focus target.
        let page = self.current();
        let result = self.results.active.get_untracked();
        let settings = self.settings_active();
        let panel = self.panel.get_untracked();
        let s = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if s.modal.get()
                    || s.panel.get_untracked() != panel
                    || s.results.active.get_untracked() != result
                    || s.settings_active() != settings
                    || s.current().as_ref().map(Rc::as_ptr) != page.as_ref().map(Rc::as_ptr)
                {
                    return;
                }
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
            || (panel == templates::PANEL && self.templates.composing.get())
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
        let panel = self.panel.get();
        self.zen.get()
            && (panel.is_empty() || (panel == "folder" && !self.folder_search_visible()))
            // A newer binding would mask the Editor's selection collapse.
            && self.current().is_some_and(|doc| {
                !doc.gate.rich_mode.get() && doc.source.has_single_caret()
            })
    }

    fn handle_rich_escape(self: &Rc<Self>, document: u64, second: bool) {
        if self.second_active.get() == second
            && self.current().is_some_and(|doc| {
                doc.id == document
                    && doc.gate.rich_mode.get()
                    && (self.zen.get()
                        || self.navigation_drawer_open()
                        || outline_panel::visible_drawer(self, &doc))
            })
        {
            self.handle_escape();
        }
    }

    fn handle_escape(self: &Rc<Self>) {
        if self.viewer.expanded() {
            viewer::exit_full(self);
            return;
        }
        if self.settings_view.cancel_recording() {
            return;
        }
        if self.escape_blocked() {
            return;
        }
        if file_actions::cancel(self)
            || tab_drag::cancel(self)
            || tab_actions::cancel_close(self)
            || workspace_motion::cancel_drop(self)
        {
            return;
        }
        let panel = self.panel.get();
        if panel == "folder" && self.search_help.get_untracked() {
            self.search_help.set(false);
        } else if panel == goto_line::PANEL {
            goto_line::escape(self);
        } else if panel == language_picker::PANEL {
            language_picker::escape(self);
        } else if panel == text_transform_panel::PANEL {
            text_transform_panel::escape(self);
        } else if !panel.is_empty() && (panel != "folder" || self.folder_search_visible()) {
            self.close_panel();
        } else if outline_panel::dismiss_drawer(self) {
            // The outline consumed this Escape.
        } else if self.toolbox_visible() {
            self.dismiss_toolbox();
        } else if self.navigation_drawer_open() {
            self.close_navigation_drawer();
            self.restore_editor_focus();
        } else if self.viewer.active.get() {
            viewer::close(self);
        } else if self.zen.get() {
            self.set_zen(false);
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
                compare_docs::PANEL
                    | goto_line::PANEL
                    | templates::PANEL
                    | text_transform_panel::PANEL
                    | language_picker::PANEL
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
                            compare_docs::PANEL
                                | goto_line::PANEL
                                | templates::PANEL
                                | text_transform_panel::PANEL
                                | language_picker::PANEL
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
    fn close_quick_on_press_outside(
        self: &Rc<Self>,
        position: &Point<Points>,
        workbench_focused: Signal<bool>,
    ) {
        if !is_quick_panel(&self.panel.get()) {
            return;
        }
        let origin_body = self
            .quick_focus_origin
            .borrow()
            .as_ref()
            .and_then(|origin| origin.document.upgrade())
            .map(|doc| doc.body);
        let position = *position;
        let generation = self.quick_generation.get();
        self.hide_quick();

        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                let in_origin_body = if let Some(body) = origin_body {
                    body.measure().await.is_some_and(|measured| {
                        Bounds {
                            origin: measured.page,
                            size: measured.frame.size,
                        }
                        .contains(&position)
                    })
                } else {
                    false
                };
                if let Some(shell) = shell.upgrade()
                    && shell.quick_generation.get() == generation
                    && (in_origin_body || !workbench_focused.get())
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
        if self.panel.with_untracked(|p| p == SPOTLIGHT_PANEL)
            && !nsh_core::element::reduce_motion()
        {
            // The logical owner and its input unmount immediately. Only
            // the old mount IDs animate out, never a reopened command.
            nsh_core::element::animate_layout(nsh_core::LayoutAnimation {
                delete: Some(nsh_core::LayoutTransition::new(
                    nsh_core::LayoutCurve::bezier(0.4, 0.0, 1.0, 1.0),
                    120.0,
                )),
                ..Default::default()
            });
        }
        self.quick_composing.set(false);
        self.find_panel.close();
        self.cancel_quick(false);
        self.panel.set(String::new());
    }

    fn focus_quick_origin(&self) {
        let origin = self.quick_focus_origin.take();
        if !self.settings_active()
            && let Some(origin) = origin
        {
            let still_open = if origin.second {
                self.visible_split()
            } else {
                self.primary()
            };
            if let Some(doc) = still_open.filter(|doc| {
                origin
                    .document
                    .upgrade()
                    .is_some_and(|before| Rc::ptr_eq(&before, doc))
            }) {
                if doc.displayed_rich() == origin.rich
                    && let Some(selection) = origin.selection
                {
                    doc.gate.restore_focus_selection(selection);
                }
                self.focus_group(if origin.second { 2 } else { 1 });
                return;
            }
        }
        self.focus_active_page();
    }
    fn search_folder(self: &Rc<Self>) {
        if sidebar_search::folder_scope(self) {
            sidebar_search::run_folder(self, false);
        } else {
            find_panel::sidebar_submit(self);
        }
    }

    fn run(self: &Rc<Self>, id: &str) {
        self.run_checked(id, |shell| shell.run_ready(id));
    }
    fn run_checked(self: &Rc<Self>, id: &str, action: impl FnOnce(&Rc<Self>)) {
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!("TX_SHELL_COMMAND id={id} modal={}", self.modal.get());
        }
        if self.modal.get() || self.panel_composing() {
            return;
        }
        if self.handoff_pending.get() {
            let resume = id == "texzi.window.close" && self.handoff_resume.borrow().is_some();
            if resume {
                self.close_window();
            }
            return;
        }
        if ((self.viewer.active.get() || self.viewer.expanded()) && document_action(id))
            || self.settings_blocks_command(id)
        {
            return;
        }
        if self.current().is_some_and(|d| d.gate.busy()) {
            self.notice
                .set(crate::i18n::text("draftclose.finishOrCancelCompositionFirst").into());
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
            self.explain(crate::i18n::text("shell.actionUnavailable"), &reason);
            return;
        }
        self.owner.run(|| action(self));
    }
    fn open_spotlight(self: &Rc<Self>, scope: QuickScope) {
        if self.panel.with(|panel| panel == SPOTLIGHT_PANEL) {
            self.quick_scope.set(scope);
            if let Some(api) = self.quick_command.api::<nsh_base::CommandApi>() {
                api.focus();
            }
            return;
        }
        results::remember_search(self);
        self.quick_focus_origin
            .replace(self.current().map(|doc| QuickFocusOrigin {
                document: Rc::downgrade(&doc),
                second: self.second_active.get(),
                rich: doc.displayed_rich(),
                selection: doc.gate.capture_focus_selection(),
            }));
        self.quick_generation
            .set(self.quick_generation.get().wrapping_add(1));
        self.quick_all_miss.set(false);
        self.palette_query.set(String::new());
        self.quick_scope.set(scope);
        self.quick_composing.set(false);
        if self.limited_scan.borrow().is_none() {
            self.quick_files.set(vec![]);
            self.quick_notice
                .set(crate::i18n::text("shell.preparingFileResults").into());
        }
        self.panel.set(SPOTLIGHT_PANEL.into());
    }
    fn routes_rich_command(&self, id: &str) -> bool {
        crate::rich_commands::handles(id)
            && (crate::rich_commands::list_indent_direction(id).is_none()
                || self.current().is_none_or(|doc| doc.displayed_rich()))
    }

    fn run_spotlight_origin_command(self: &Rc<Self>, id: &str, stale_notice: &str) {
        let origin = self.quick_focus_origin.take();
        self.hide_quick();
        let origin_doc = origin.as_ref().and_then(|origin| {
            let saved = origin.document.upgrade()?;
            self.current()
                .filter(|doc| self.second_active.get() == origin.second && Rc::ptr_eq(&saved, doc))
        });
        let still_at_origin =
            origin_doc
                .as_ref()
                .zip(origin.as_ref())
                .is_some_and(|(doc, origin)| {
                    doc.displayed_rich() == origin.rich
                        && origin.selection.is_some()
                        && doc.gate.capture_focus_selection() == origin.selection
                });
        if !still_at_origin {
            self.notice.set(stale_notice.into());
            if let Some(doc) = origin_doc
                && !self.settings_active()
                && !self.modal.get()
                && !doc.controls.open()
                && self.open_title_menu.with(Option::is_none)
                && self.window.state().is_none_or(|window| window.focused)
            {
                self.focus_active_page();
            }
            return;
        }
        self.run(id);
        if self.panel.get().is_empty()
            && !self.modal.get()
            && !self.current().is_some_and(|d| d.controls.open())
        {
            self.restore_editor_focus();
        }
    }
    fn run_ready(self: &Rc<Self>, id: &str) {
        if self.viewer.expanded() && matches!(id, "texzi.view.toggleFullScreen" | "texzi.tab.close")
        {
            viewer::exit_full(self);
            return;
        }
        if let Some(option) = find_panel::Toggle::command(id) {
            find_panel::change(self, option);
            return;
        }
        if self.routes_rich_command(id) {
            self.markdown_command(id);
            return;
        }
        match id {
            "texzi.find.inFolder" => {
                self.toolbox_open.set(false);
                if !self.zen.get() {
                    self.drawer().set(true);
                }
                self.zen_window.reveal_folder_search();
                self.panel.set("folder".into());
            }
            "texzi.file.new" => self.add_blank(),
            "texzi.file.open" => self.pick(false),
            "texzi.folder.open" => self.pick(true),
            "texzi.file.save" => self.save(false, false),
            "texzi.file.saveAs" => self.save(false, true),
            line_endings::COMMAND => line_endings::open(self),
            "texzi.file.saveAll" => self.save(true, false),
            "texzi.folder.close" => self.close_workspace(),
            "texzi.window.close" => self.close_window(),
            "texzi.tab.close" => {
                if self.viewer.active.get() {
                    viewer::close(self);
                    return;
                }
                if let Some(id) = self.results.active.get() {
                    results::close(self, id);
                    return;
                }
                let target = if self.settings_active() {
                    tab_actions::Target::Settings
                } else if let Some(doc) = self.visible_split().filter(|_| self.second_active.get())
                {
                    tab_actions::Target::Secondary(doc.id)
                } else {
                    tab_actions::Target::Document(self.active.get())
                };
                tab_actions::request_close(self, target);
            }
            "texzi.window.new" => match session_recovery::spawn_blank_window() {
                Ok(()) => self.notifications.post(
                    "new-window",
                    notifications::Severity::Success,
                    crate::i18n::Message::Resource("shell.openedANewTexziWindow"),
                    "",
                    None,
                ),
                Err(e) => self.explain(
                    crate::i18n::text("shell.cannotOpenANewWindow"),
                    &e.to_string(),
                ),
            },
            "texzi.group.splitRight" | "texzi.group.splitDown" => {
                self.split_editor(id.ends_with("Down"))
            }
            "texzi.group.joinAll" => {
                self.leave_second_group();
                self.settings_pane.set(None);
                self.notice.set(
                    crate::i18n::text("shell.mergedIntoOneGroupDocumentHistoryUnchanged").into(),
                );
            }
            "texzi.tab.reopenClosed" => self.reopen_closed_tab(),
            "texzi.tab.next" | "texzi.tab.previous" => self.step_document_tab(id.ends_with("next")),
            "texzi.sidebar.toggle" => {
                workspace_motion::library_transition();
                if self.toolbox_visible() {
                    self.dismiss_toolbox();
                } else {
                    let drawer = self.drawer();
                    let closing = drawer.get();
                    drawer.set(!closing);
                    if closing && window_metrics::sidebar_is_drawer(self.content_width()) {
                        self.restore_editor_focus();
                    }
                }
            }
            "texzi.editor.toggleWrap" => {
                if let Some(doc) = self.current() {
                    let wrap = !self.source_wrap(&doc);
                    doc.wrap.set(Some(wrap));
                    self.notice.set(
                        if wrap {
                            crate::i18n::text("shell.wordWrapOnInThisTextView")
                        } else {
                            crate::i18n::text("shell.wordWrapOffInThisTextView")
                        }
                        .into(),
                    );
                }
            }
            "texzi.view.pageZoomIn" => {
                workspace_motion::page_zoom(self, workspace_motion::Zoom::In);
            }
            "texzi.view.pageZoomOut" => {
                workspace_motion::page_zoom(self, workspace_motion::Zoom::Out);
            }
            "texzi.view.pageZoomReset" => {
                workspace_motion::page_zoom(self, workspace_motion::Zoom::Reset);
            }
            "texzi.view.toggleZen" => self.toggle_zen(),
            crate::native_menu::TYPEWRITER_COMMAND => {
                self.toggle_writing_mode(writing_modes::Mode::Typewriter)
            }
            crate::native_menu::WRITING_SPOTLIGHT_COMMAND => {
                self.toggle_writing_mode(writing_modes::Mode::Spotlight)
            }
            crate::native_menu::OUTLINE_COMMAND => outline_panel::toggle(self),
            "texzi.view.exitZen" => self.set_zen(false),
            "texzi.view.toggleFullScreen" => self.toggle_plain_full_screen(),
            "texzi.commandPalette.open" => self.open_spotlight(QuickScope::Commands),
            "texzi.navigation.spotlight" => self.open_spotlight(QuickScope::All),
            "texzi.navigation.quickOpen" => self.open_spotlight(QuickScope::Files),
            "texzi.updates.open" => {
                self.settings_view.open_updates();
                self.open_settings(true);
            }
            "texzi.settings.open" => {
                self.settings_view.open_appearance();
                self.open_settings(true);
            }
            "texzi.view.openPagedPreview" => large_file::show_current_page(self),
            goto_line::COMMAND => goto_line::open(self),
            "texzi.compare.open" => compare_docs::open(self),
            "texzi.find.openResultsAsDocument" => results::open(self),

            text_transform_panel::FORMAT => text_transform_panel::open_format(self),
            text_transform_panel::COMMAND => text_transform_panel::open(self),
            crate::rich_links::OPEN_COMMAND => {
                if let Some(doc) = self.current()
                    && let Err(message) = doc.gate.open_current_link()
                {
                    self.notice.set(message);
                }
            }
            "texzi.group.focusIndex" => self.panel.set("groups".into()),
            "texzi.markdown.toggleSource" => {
                if let Some(doc) = self.current() {
                    let target = !doc.displayed_rich();
                    self.choose_editor_mode(doc, target);
                }
            }
            "texzi.find.open" => find_panel::open(self, false),
            "texzi.find.next" => self.find(false),
            "texzi.find.previous" => self.find(true),
            "texzi.find.close" => self.close_panel(),
            "texzi.find.replaceOne" | "texzi.find.replaceAll" => {
                find_panel::replace(self, id.ends_with("All"))
            }
            "texzi.multicursor.selectAllOccurrences" if find_panel::is_open(&self.panel.get()) => {
                find_panel::select_all(self)
            }
            "texzi.find.selectAllMatches" => find_panel::select_all(self),
            "texzi.appearance.light" => self.set_theme("light"),
            "texzi.appearance.dark" => self.set_theme("dark"),
            "texzi.help.guide" => self.explain(
                crate::i18n::text("shell.userGuide"),
                &shortcut_routes::guide(&self.settings),
            ),
            "texzi.help.about" => self.explain(
                crate::i18n::text("shell.aboutTexzi"),
                crate::i18n::text("shell.texziANativeWindowsEditorCodeSnippets"),
            ),
            _ => {
                if let Some(command) = source_command(id) {
                    if let Err(e) = self.source_action(command) {
                        self.notice.set(e);
                    }
                }
            }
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
                    let reading = (!restore_position && viewport_top.is_none())
                        .then(|| reading::capture_mode(&doc))
                        .flatten();
                    let trace = std::env::var_os("TEXZI_TRACE_IME").as_deref()
                        == Some(std::ffi::OsStr::new("1"));
                    if trace {
                        doc.trace_mode_view("before");
                    }
                    if !restore_position {
                        doc.retained_scroll.set(None);
                    }
                    if target_rich {
                        doc.gate.to_rich_in_background(&still_open).await;
                    } else {
                        *doc.folded_blocks.borrow_mut() = doc
                            .source
                            .snapshot()
                            .ok()
                            .zip(doc.rich_reference.api::<RichEditorApi>())
                            .map(|(source, view)| {
                                (source.revision, view.collapsed_block_positions())
                            });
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
                                if !restore_position && !reading::restore_mode(&doc, reading) {
                                    api.reveal_primary_caret(viewport_top);
                                }
                                if active {
                                    api.focus();
                                }
                            }
                        } else if let Some(api) = doc.reference.api::<EditorApi>() {
                            if !reading::restore_mode(&doc, reading) {
                                api.reveal_primary_caret(viewport_top);
                            }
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
        let target = Rc::new(rich_toolbar::SelectionTarget::capture(&doc));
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
                        && target.still_matches(&doc)
                        && doc.pending_mode.get().is_none()
                        && !shell.escape_blocked()
                };
                if !can_open() {
                    return;
                }
                let code_block = doc.controls.code.can_indent_here();
                let actions = FORMAT_ACTIONS.iter().copied().map(|(key, action)| {
                    let label = crate::i18n::text(key);
                    let action = action.resolve_indent(code_block);
                    (label, action)
                });
                let ids: Vec<_> = actions
                    .clone()
                    .filter_map(|(_, action)| action.command_id())
                    .collect();
                let availability = rich_toolbar::format_availability(&shell, &doc, &ids);
                let mut items: Vec<_> = actions
                    .map(|(label, action)| {
                        let shell = shell.clone();
                        let doc = doc.clone();
                        let target = target.clone();
                        let reason = action
                            .command_id()
                            .and_then(|id| availability.get(id))
                            .and_then(|state| state.as_ref().err());
                        let caption = reason.map_or_else(
                            || label.to_owned(),
                            |reason| format!("{label} · {reason}"),
                        );
                        MenuItem::new(caption)
                            .disabled(
                                reason.is_some()
                                    || (matches!(action, FormatAction::Image)
                                        && !doc.controls.resources.image_target()),
                            )
                            .on_select(move || {
                                if shell.second_active.get() == second
                                    && !shell.escape_blocked()
                                    && !shell.handoff_pending.get()
                                    && target.still_matches(&doc)
                                    && action.command_id().is_none_or(|id| {
                                        rich_toolbar::format_unavailable(&shell, &doc, id).is_none()
                                    })
                                {
                                    shell.format_action(&doc, action);
                                }
                            })
                    })
                    .collect();
                // Keep every action accessible in one native menu even in Zen
                // or a split too small to fit the four pinned inline buttons.
                for boundary in [16, 14, 13, 11, 9, 6, 4] {
                    items.insert(boundary, MenuItem::separator());
                }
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
                        let label = width.map_or_else(
                            || crate::i18n::text("shell.useSettings").to_owned(),
                            |width| crate::i18n::format("shell.columns", &[("width", &width)]),
                        );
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
            FormatAction::BlockActions => {
                if let Some(api) = doc.rich_reference.api::<RichEditorApi>() {
                    api.request_current_block_menu();
                }
                return;
            }
            FormatAction::Link => doc.controls.resources.begin(ResourceKind::Link),
            FormatAction::Image if !doc.controls.resources.image_target() => return,
            FormatAction::Image => doc.controls.resources.begin(ResourceKind::Image),
            FormatAction::Table => return self.open_table_toolbox(doc),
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
            "texzi.compare.open" | "texzi.find.openResultsAsDocument"
        )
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
                | "texzi.view.pageZoomIn"
                | "texzi.view.pageZoomOut"
                | "texzi.view.pageZoomReset"
                | crate::native_menu::TYPEWRITER_COMMAND
                | crate::native_menu::WRITING_SPOTLIGHT_COMMAND
                | crate::native_menu::OUTLINE_COMMAND
                | "texzi.view.exitZen"
                | "texzi.view.toggleFullScreen"
                | "texzi.commandPalette.open"
                | "texzi.navigation.spotlight"
                | "texzi.navigation.quickOpen"
                | "texzi.settings.open"
                | "texzi.updates.open"
                | "texzi.view.openPagedPreview"
                | "texzi.navigation.gotoLine"
                | text_transform_panel::FORMAT
                | text_transform_panel::COMMAND
                | crate::rich_links::OPEN_COMMAND
                | "texzi.group.splitRight"
                | "texzi.group.splitDown"
                | "texzi.group.joinAll"
                | "texzi.group.focusIndex"
                | "texzi.markdown.toggleSource"
                | "texzi.find.open"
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
                | "texzi.find.next"
                | "texzi.find.previous"
                | "texzi.find.replaceOne"
                | "texzi.find.replaceAll"
                | "texzi.find.selectAllMatches"
                | "texzi.editor.toggleWrap"
                | "texzi.navigation.gotoLine"
                | text_transform_panel::FORMAT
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
fn clear_editor_focus(focus: Signal<Option<bool>>, rich: bool) {
    if untracked(|| focus.try_get()) == Some(Some(rich)) {
        focus.try_set(None);
    }
}

fn source_editor_unmounted(laid_out: Signal<bool>, focus: Signal<Option<bool>>) {
    laid_out.try_set(false);
    clear_editor_focus(focus, false);
}

fn editor(s: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    #[cfg(windows)]
    if let Some(case) = nsh_platform_windows::synthetic_edits::configuration()
        && !second
        && doc
            .path
            .get_untracked()
            .as_ref()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| Some(p) == case.file.canonicalize().ok())
    {
        let pane = doc.clone();
        let shell = s.clone();
        let bound = Cell::new(false);
        effect(move || {
            let active = pane.gate.rich_mode.get() == case.rich
                && shell.split.get().is_none()
                && !shell.settings_active()
                && shell.current().is_some_and(|d| Rc::ptr_eq(&d, &pane));
            if !active {
                if bound.get() {
                    case.invalidate()
                }
                return;
            }
            if !bound.replace(true) {
                use sha2::{Digest, Sha256};
                let view = pane.gate.selection_view();
                let Some(snapshot) = view.body_snapshot() else {
                    return;
                };
                if snapshot.body.len_bytes() != 1_180_000 {
                    return;
                }
                let mut hash = Sha256::new();
                for chunk in snapshot.body.source().chunks() {
                    hash.update(chunk.as_bytes());
                }
                if format!("{:x}", hash.finalize()) == case.sha {
                    case.bind(std::ptr::from_ref(view).addr(), snapshot.revision.0);
                }
            }
        });
        cleanup(move || case.invalidate());
    }
    let shortcut_settings = s.settings.clone();
    let shortcut_table = computed(move || shortcut_settings.app_shortcuts());
    let handoff = s.handoff_pending;
    let spacing = s.settings.clone();
    let spacing_gate = doc.gate.clone();
    effect(move || {
        let enabled = spacing
            .effective(settings::MARKDOWN_AUTO_CJK_SPACING, None)
            .0
            .as_bool()
            .unwrap_or_default();
        spacing_gate.set_auto_cjk_spacing(enabled);
        let (trigger, _) = spacing.effective(settings::MARKDOWN_COMMAND_TRIGGER, None);
        spacing_gate.set_slash_trigger(crate::rich_owner::SlashTrigger::from_setting(
            trigger.as_str().unwrap_or_default(),
        ));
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
    reading::bind(&s, &doc);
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
    let size_doc = doc.clone();
    let height_doc = doc.clone();
    let font_shell = s.clone();
    let map_shell = s.clone();
    let map_document = doc.clone();
    let viewport = doc.auxiliary.viewport;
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
    let breadcrumb_doc = doc.clone();
    let breadcrumb_shell = s.clone();
    let toolbar_doc = doc.clone();
    let toolbar_shell = s.clone();
    let toolbar_visible_doc = doc.clone();
    let path = doc.path;
    let root = s.root;
    let zen_doc = doc.clone();
    let status = doc.gate.status;
    let has_status = computed(move || status.with(|s| !s.is_empty()));
    let zen = s.zen;
    let reading_progress = fullscreen_zen::reading_progress(&s);
    let document_chrome = fullscreen_zen::document_chrome_fraction(&s);
    let has_toolbar = computed(move || can_show_mode_button(&toolbar_visible_doc));
    let switch_shell = s.clone();
    let switch_doc = doc.clone();
    let shelf = computed({
        let s = s.clone();
        move || s.is_bookshelf()
    });
    let show_switch = computed(move || !zen.get() && has_toolbar.get());
    let shelf_open = computed(move || shelf.get() && rich_mode.get() && show_switch.get());
    let shelf_progress = mode_switch::progress(shelf_open, 220);
    let reveal = mode_switch::Reveal::new();
    let toolbar_visible =
        computed(move || show_switch.get() && (rich_mode.get() || shelf_progress.get() > 0.0));
    let toolbar_inset = computed(move || {
        px(if has_toolbar.get() && rich_mode.get() {
            rich_toolbar::HEIGHT * document_chrome()
        } else if has_toolbar.get() && shelf.get() {
            16.0 * document_chrome()
        } else {
            0.0
        })
    });
    // With a notice in flow, the rich viewport must stop at the notice.
    // Otherwise it extends behind the sticky toolbar as before.
    let underlap = computed(move || {
        if has_status.get() {
            px(0.0)
        } else {
            toolbar_inset.get()
        }
    });
    let markdown_doc = doc.clone();
    let markdown = computed(move || markdown_doc.is_markdown());
    let column_shell = s.clone();
    let numbered_lines = {
        let shell = s.clone();
        let gate = doc.gate.clone();
        computed(move || {
            if rich_mode.get() && shell.preference(settings::LINE_NUMBERS) == true {
                #[cfg(windows)]
                let _marks = nsh_platform_windows::synthetic_edits::flow::marks(|| {
                    std::ptr::from_ref(gate.selection_view()).addr()
                });
                gate.source_line_marks()
            } else {
                (0, Vec::new())
            }
        })
    };
    let gutter_width = move || {
        numbered_lines.with(|(lines, _)| nsh_base::rich_editor::view::source_gutter_width(*lines))
    };
    // Do not prime the text engine with a narrow-column width that it
    // would replay on the next edit. Only infer the initial padding when
    // the whole ordinary editor has a conservative lower bound.
    let initial_column = untracked(|| {
        if !cfg!(windows)
            || second
            || !rich_mode.get()
            || s.is_bookshelf()
            || s.zen.get()
            || s.zen_window.changing.get()
            || s.split.get().is_some()
            || s.recovery_split.borrow().is_some()
            || s.settings_pane.get().is_some()
            || s.settings_active()
            || !s.panel.get().is_empty()
            || s.toolbox_visible()
            || doc.pending_mode.get().is_some()
            || s.preference(settings::MINIMAP) != "off"
        {
            return None;
        }
        window_metrics::responsive_client_width().and_then(|client| {
            let client = client / window_metrics::ui_scale(&s.settings);
            let side = window_metrics::sidebar_width(client, s.sidebar_preference(), false);
            // Both group margins, the paper border and a rounding allowance.
            let width = client - metric("rail") - side - 2.0 * (4.0 + shell_border().0);
            (width - 4.0 >= 600.0).then_some(width)
        })
    });
    let initial_wide = initial_column.is_some();
    let initial_table = initial_column.filter(|_| untracked(|| s.inline_sidebar_open()));
    #[cfg(all(test, windows))]
    let initial_table = initial_table.filter(|_| !reading_column_tests::NO_TABLE_HINT.get());
    let available = signal(None::<Size<Points>>);
    let horizontal_inset = computed(move || {
        if available
            .get()
            .map_or(initial_wide, |size| size.width.0 >= 600.0)
        {
            24.0
        } else {
            8.0
        }
    });
    let column_doc = doc.clone();
    let target_width = computed(move || {
        column_shell.zen_reading_width(&column_doc, rich_mode.get(), column_doc.page_zoom.scale())
            + px(gutter_width())
    });
    let column_shell = s.clone();
    let reading_width = computed(move || {
        let progress = reading_progress();
        let normal = || {
            rich_mode.get().then(|| {
                let body = column_shell
                    .preference(settings::MARKDOWN_CONTENT_WIDTH)
                    .as_u64()
                    .unwrap_or(720) as f32;
                px(body + horizontal_inset.get() * 2.0 + gutter_width())
            })
        };
        if progress == 0.0 {
            return normal();
        }
        let target = target_width.get();
        if progress == 1.0 {
            return Some(target);
        }
        let viewport = available.get().map_or(0.0, |size| size.width.0);
        if viewport <= 0.0 {
            return normal();
        }
        let start = normal().map_or(viewport, |width| width.0.min(viewport));
        Some(px(start + (target.0.min(viewport) - start) * progress))
    });
    let paper_size = signal(Size {
        width: px(0.0),
        height: px(0.0),
    });
    let path_mode = computed(move || !shelf.get() && !rich_mode.get());
    // A zero-width layout is a real report. Only before the first report can
    // a normal, inline sidebar seed the table tracks from the paper cap.
    let provisional = signal(initial_table);
    let table_preferences = s.clone();
    let table_display_width = computed(move || {
        if table_preferences.preference(settings::FIT_TABLES) == false {
            return None;
        }
        let paper = match provisional.get() {
            Some(limit) => reading_width.get().map_or(limit, |w| w.0.min(limit)),
            None => paper_size.get().width.0,
        };
        let width = paper - horizontal_inset.get() * 2.0 - gutter_width();
        (width > 0.0 && !zen.get()).then(|| px(width))
    });

    let rich_padding = move || horizontal_inset.get() * (1.0 - reading_progress());
    let rich_spotlight_insets = move || {
        let padding = rich_padding();
        (padding + gutter_width(), padding)
    };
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
            if paper_size.get_untracked() != bounds.size {
                paper_size.set(bounds.size);
            }
            if provisional.get_untracked().is_some(){provisional.set(None);}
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
                let row_height = signal(0.0);
                let title = view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .on_layout(move |bounds: &Bounds<Points>| {
                        let height = bounds.size.height.0;
                        if row_height.get_untracked() != height {
                            row_height.set(height);
                        }
                    })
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
                            (true, _) => crate::i18n::text("savestatus.unsaved"),
                            (false, true) => crate::i18n::text("savestatus.saved"),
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
                    );
                let moving_title = move || reading_progress() < 1.0;
                view()
                    .flex_shrink_0()
                    .style_when(moving_title, |style| {
                        style
                            .h(move || px((64.0 + 12.0 + row_height.get()) * reading_progress()))
                            .overflow_hidden()
                    })
                    .child(
                        title
                            .mt(move || px(64.0 * reading_progress()))
                            .mb(move || px(12.0 * reading_progress())),
                    )
            },
        ))
        .child(when(has_status, move || {
            view()
                .flex_shrink_0()
                .px(px(16.0))
                .py(px(4.0))
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || status.get())
                        .number_of_lines(2)
                        .text_overflow(EllipsizeMode::Tail),
                )
        }))
        .child(
            when(rich_mode, move || {
                let initial_scroll = session_recovery::initial_scroll(&rich_restore, true);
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
                let outline = focus_doc.auxiliary;
                let outline_view = Rc::new(Cell::new(None));
                let unmounted_outline_view = outline_view.clone();
                cleanup(move || {
                    clear_editor_focus(editing_focus, true);
                    if let Some(node) = unmounted_outline_view.get() {
                        outline.rich_view_unmounted(node);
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
                viewer::provide(&escape, &focus_doc, second);
                crate::raw_block_controls::provide(rich.clone(), controls_owner, focus.clone());
                let table = table_hud::TableHud::new(escape.clone(), focus_doc.clone(), second);
                let slash = rich_slash::SlashPicker::new(escape.clone(), focus_doc.clone(), second);
                let equation = rich_equation::layer(escape.clone(), focus_doc.clone(), second);
                let equation_entries =
                    rich_equation::edit_entries(escape.clone(), focus_doc.clone(), second);
                let block_menu = rich_block_menu::handler(
                    escape.clone(), focus_doc.clone(), second, slash.clone(),
                );
                wiki_navigation::bind(&escape, &focus_doc, second);
                let paste_gate = focus_doc.gate.clone();
                let image_document_path = focus_doc.path;
                let rich_escape = table.clone();
                let typography = controls_shell.clone();
                let zoomed = focus_doc.clone();
                let fold_doc = focus_doc.clone();
                let typewriter_shell = escape.clone();
                let typewriter_doc = focus_doc.clone();
                // Use the native view that owns the editor and its viewport tools.
                let focus_scope = body;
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
                            .on_layout(move |bounds: &Bounds<Points>| {
                                if bounds.size.width > px(0.0)
                                    && bounds.size.height > px(0.0)
                                    && let Some(node) = rich_reference.node()
                                    && outline_view.get() != Some(node)
                                    && rich_reference.api::<RichEditorApi>().is_some()
                                {
                                    outline_view.set(Some(node));
                                    outline.rich_view_mounted(node);
                                }
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .child(
                                nsh_base::rich_editor::view::rich_editor()
                                    .document_scroll_id(second.then(|| SharedString::from("rich-editor-document-scroll.secondary")))
                                    .native_overlay_scrollbar(true)
                                    .initial_scroll_offset(initial_scroll)
                                    .component_ref(&rich_reference)
                                    .editor(rich.session())
                                    // Expand just the rich scroller behind the
                                    // overlay. Its content keeps the initial gap.
                                    .mt(move || px(-underlap.get().0))
                                    .viewport_top_inset(move || underlap.get())
                                    .centered_caret_scroll_tail(move || {
                                        typewriter_shell.writing_mode_active(writing_modes::Mode::Typewriter)
                                            && typewriter_shell.second_active.get() == second
                                            && typewriter_shell.current().is_some_and(|current| {
                                                Rc::ptr_eq(&current, &typewriter_doc)
                                            })
                                    })
                                    .editable(move || !handoff.get())
                                    .source_line_count(move || numbered_lines.with(|(count, _)| *count))
                                    .source_line_numbers(move || numbered_lines.with(|(_, marks)| marks.clone()))
                                    .outline_folding(true)
                                    .markdown_table_layout(true)
                                    .code_block_horizontal_scroll(true)
                                    .leading_block_gutter(true)
                                    .initial_collapsed_blocks(move || {
                                        let Ok(source) = fold_doc.source.snapshot() else {
                                            return Vec::new();
                                        };
                                        fold_doc.folded_blocks.borrow()
                                            .as_ref()
                                            .filter(|(revision, _)| *revision == source.revision)
                                            .map(|(_, positions)| positions.clone())
                                            .unwrap_or_default()
                                    })
                                    .on_block_menu_request(block_menu)
                                    .application_shortcuts(move || shortcut_table.with(shortcut_routes::rich_keys))
                                    .content_padding(move || {
                                        let progress = reading_progress();
                                        let inset = px(rich_padding());
                                        Some(nsh_core::EdgeInsets {
                                            left: inset,
                                            right: inset,
                                            top: px(16.0 + 8.0 * progress) + underlap.get(),
                                            bottom: px(32.0 * (1.0 - progress)),
                                        })
                                    })
                                    .classes(move || {
                                        let size = typography.rich_body_font_size() * zoomed.page_zoom.scale();
                                        list_display::classes(&typography,&zoomed,size,zen.get())
                                    })
                                    .table_display_width(move || table_display_width.get())
                                    .auto_focus(move || {
                                        settings_tab.get() != SettingsTab::Active
                                            && rich_focus.get() == second
                                            && !switching_mode
                                    })
                                    .content_layer(equation_entries)
                                    .viewport_layer(
                                        view()
                                            .absolute()
                                            .inset(px(0.0))
                                            .pointer_events(PointerEvents::BoxNone)
                                            .child(table.layer(focus))
                                            .child(equation),
                                    )
                                    .bubble_menu(view().items_start().child(slash.layer(paper_size)))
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
                let initial_scroll = session_recovery::initial_scroll(&source_restore, false);
                let stops = tab_shell.clone();
                let tab_shell = tab_shell.clone();
                let tab_doc = tab_doc.clone();
                let size_shell = size_shell.clone();
                let height_shell = height_shell.clone();
                let font_shell = font_shell.clone();
                let font_doc = source_focus_doc.clone();
                let focus_shell = source_focus_shell.clone();
                let focus_doc = source_focus_doc.clone();
                let laid_out = focus_doc.source_editor_laid_out;
                let editing_focus = focus_doc.editing_focus;
                let switching_mode = focus_doc.pending_mode.get_untracked().is_some();
                cleanup(move || source_editor_unmounted(laid_out, editing_focus));
                let blur_shell = focus_shell.clone();
                let blur_doc = focus_doc.clone();
                let lines_shell = lines_shell.clone();
                let folder_source = folder_source.clone();
                let wrap_shell = wrap_shell.clone();
                let wrap_doc = wrap_doc.clone();
                let wrap_limit_doc = wrap_doc.clone();
                let wrap_limited = computed(move || wrap_limit_doc.source_wrap_limited());
                let map_shell = map_shell.clone();
                let map_document = map_document.clone();
                let map_enabled =
                    computed(move || outline_panel::minimap_visible(&map_shell, &map_document));
                let syntax_doc = source_focus_doc.clone();
                let syntax = computed(move || syntax_doc.source_syntax());
                let find_feedback = finder.clone();
                let find_target = find_doc.clone();
                let find_scroll = finder.clone();
                let scroll_doc = find_doc.clone();
                let find_marks = finder.clone();
                let mark_doc = find_doc.clone();
                let mut classes = nsh_base::editor::EditorClasses::default();
                // Reserve the first 6 DIP for the number marker without growing the gutter.
                classes.gutter = Some("pl-[6px] pr-0".into());
                classes.content = Some("pl-[3px]".into());
                classes.line_number = Some("text-(--muted-readable)".into());
                classes.active_line_number = Some("text-(--iris) font-semibold".into());
                classes.active_line = Some("bg-(--paper-active-line)".into());
                let links = link_completion::Provider::new(&source_focus_shell, &source_focus_doc);
                let editor = nsh_base::editor::editor()
                    .completion(move || markdown.get())
                    .completion_trigger_characters(vec!["](".into(), "#".into(), "/".into(), ".".into(), " ".into(), "\\".into()])
                    .on_completion_request(move |request: &nsh_base::editor::EditorCompletionRequest| links.request(request))
                    .styles(move || source_selection_style(syntax.get()))
                    .application_shortcuts(move || shortcut_table.with(shortcut_routes::retired_editor_keys))
                    .initial_scroll_offset(initial_scroll)
                    .initial_scroll_anchor(source_restore.source_anchor.get())
                    .middle_button_rectangle(true)
                    .native_overlay_scrollbar(true)
                    .read_only(move || handoff.get())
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
                                        if code_overlays(syntax.get()) { code_hit_class(true) }
                                        else { "bg-(--apricot-soft) text-(--warning-fg) underline" }.into(),
                                    );
                                    marks.push(mark);
                                }
                            }
                        }
                        marks.extend(find_panel::source_marks(&find_marks, &mark_doc));
                        marks
                    })
                    .tab_size(move || Some(tab_shell.tab_size(&tab_doc)))
                    .tab_display_width(move || Some(stops.tab_display_width()))
                    .hard_tabs(false)
                    .soft_wrap(move || {
                        !wrap_limited.get() && wrap_shell.source_wrap_preference(&wrap_doc)
                    })
                    .font_family(move || Some(SharedString::from(font_shell.source_font_family(&font_doc))))
                    .font_size({
                        let doc = size_doc.clone();
                        move || px(size_shell.source_font_size() * doc.page_zoom.scale())
                    })
                    .line_height({
                        let doc = height_doc.clone();
                        move || px(height_shell.source_font_size() * doc.page_zoom.scale() * 1.5)
                    })
                    .line_numbers(move || lines_shell.preference(settings::LINE_NUMBERS) == true)
                    .w_full()
                    .flex_1()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .min_h(px(0.0));
                view()
                    .element_ref(&body)
                    .flex_row()
                    .size_full()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .on_layout(move |_: &Bounds<Points>| laid_out.set(true))
                    .child(editor)
            }),
        )
        .children(writing_modes::editor_layer(
            s.clone(),
            doc.clone(),
            second,
            rich_spotlight_insets,
        ));

    let content = fullscreen_zen::animate_chrome(
        view().flex_1().min_w(px(0.0)).min_h(px(0.0)),
        &s,
        fullscreen_zen::Chrome::Prose,
    )
    .on_layout(move |bounds: &Bounds<Points>| {
        if available.get_untracked() != Some(bounds.size) {
            available.set(Some(bounds.size));
        }
    })
    .child(content);

    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(metric("paperRadius")))
        .overflow_hidden()
        .child(when(
            {
                let shell = breadcrumb_shell.clone();
                move || !zen.get() && !shell.is_bookshelf()
            },
            move || {
                view()
                    .flex_shrink_0()
                    .h(move || px(workbench_chrome::OMNIBAR_HEIGHT * document_chrome()))
                    .overflow_hidden()
                    .style_when(move || document_chrome() == 0.0, |style| style.invisible())
                    .child(document_path_row(
                        breadcrumb_shell.clone(),
                        breadcrumb_doc.clone(),
                    ))
            },
        ))
        .child(
            view()
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .relative()
                        .flex_1()
                        .min_h(px(0.0))
                        // Keep the ancillary controls and source viewport
                        // below the overlay; the rich scroller extends behind it.
                        .pt(move || toolbar_inset.get())
                        .child(outline_panel::layout(
                            s.clone(),
                            doc.clone(),
                            second,
                            content,
                        ))
                        .child(find_panel::overlay(s.clone(), doc, toolbar_inset))
                        .child(templates::overlay(s.clone(), second))
                        .child(text_transform_panel::overlay(s, second)),
                )
                .child(when(
                    move || toolbar_visible.get(),
                    move || {
                        view()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .style_when(
                                move || document_chrome() < 1.0,
                                |style| style.h(move || toolbar_inset.get()).overflow_hidden(),
                            )
                            .style_when(move || document_chrome() == 0.0, |style| style.invisible())
                            .z_index(4)
                            .style_when(
                                move || shelf.get(),
                                |v| {
                                    v.left(move || {
                                        px((paper_size.get().width.0 - 16.0 - mode_switch::SLOT)
                                            .max(0.0)
                                            * (1.0 - shelf_progress.get()))
                                    })
                                    .overflow_hidden()
                                },
                            )
                            .style_when(
                                move || !rich_mode.get(),
                                |v| v.pointer_events(PointerEvents::None),
                            )
                            .accessibility_elements_hidden(move || !rich_mode.get())
                            .child(rich_toolbar::toolbar(
                                toolbar_shell.clone(),
                                toolbar_doc.clone(),
                                second,
                                reveal,
                            ))
                    },
                )),
        )
        .child(when(
            move || show_switch.get(),
            move || {
                // Move the measured hit target with the icons, including UIA bounds.
                let in_path = mode_switch::progress(path_mode, 180);
                mode_switch::toggle(switch_shell.clone(), switch_doc.clone(), second, reveal)
                    .absolute()
                    .right(move || {
                        let edge = 8. + mode_switch::WING;
                        px(if shelf.get() {
                            edge
                        } else {
                            edge + 30. * in_path.get()
                        })
                    })
                    .top(move || {
                        px(if shelf.get() {
                            7.5
                        } else {
                            let rich_top = workbench_chrome::OMNIBAR_HEIGHT + 7.5;
                            rich_top + (2.5 - rich_top) * in_path.get()
                        })
                    })
                    .z_index(5)
                    .style_when(move || document_chrome() == 0.0, |v| v.invisible())
            },
        ))
}

fn document_path_row(shell: Rc<Shell>, doc: Rc<Document>) -> impl IntoElement {
    let mode = doc.clone();
    view()
        .test_id(workbench_chrome::OMNIBAR_ID)
        .h(px(workbench_chrome::OMNIBAR_HEIGHT))
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .pl(px(10.0))
        .pr(px(8.0))
        .gap(px(6.0))
        .flex_shrink_0()
        .border_b(px(workbench_chrome::OMNIBAR_DIVIDER))
        .border_b_color(|| color("seam"))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(breadcrumbs::render_document(shell.clone(), doc)),
        )
        .child(when(
            move || can_show_mode_button(&mode) && !mode.displayed_rich(),
            || {
                view()
                    .test_id("texzi.path.mode-slot")
                    .w(px(mode_switch::SLOT))
                    .flex_shrink_0()
            },
        ))
        .child(workbench_chrome::omnibar_split_control(shell))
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

fn can_show_mode_button(doc: &Document) -> bool {
    doc.editable_body_ready()
        && (doc.is_markdown() || doc.displayed_rich() || doc.pending_mode.get().is_some())
}

fn mode_button(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> View {
    let pending = doc.pending_mode;
    let focus = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());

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
            icon_button(
                SOURCE_ICON,
                crate::i18n::text("shell.switchToPlainText"),
                metric("modeWidth"),
                18.0,
            )
            .size_full()
            .flex_row()
            .gap(px(3.0))
            .child(
                text(move || {
                    if label.displayed_rich() {
                        crate::i18n::text("shell.plainText")
                    } else {
                        crate::i18n::text("shell.richText")
                    }
                })
                .text_size(px(11.0)),
            )
            .bg(move || {
                selected_surface().opacity(if backdrop.displayed_rich() { 0.0 } else { 0.35 })
            })
            .accessibility_label(move || {
                Some(SharedString::from(if name.displayed_rich() {
                    crate::i18n::text("shell.switchToPlainText")
                } else {
                    crate::i18n::text("shell.switchToRichText")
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
        .label(|| crate::i18n::text("shell.formattingCommands"))
        .accessibility_state(nsh_core::AccessibilityState {
            has_popup: true,
            ..Default::default()
        })
        .items_center()
        .justify_center()
        .app_class(CONTROL_STATES)
        .rounded(px(6.0))
        .w(px(29.0))
        .h(px(29.0))
        .child(hints::with_label(
            hints::Group::Format,
            "context-menu",
            || crate::i18n::text("richtoolbar.moreFormatting"),
            "",
            || true,
        ))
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
        .child(shell_glyph("context-menu", 16.0))
}

fn document_paper(
    shell: Rc<Shell>,
    second: bool,
    content: impl IntoElement,
    active: impl Fn() -> bool + 'static,
    zen: Signal<bool>,
) -> impl IntoElement {
    let reading_progress = fullscreen_zen::reading_progress(&shell);
    let document_chrome = fullscreen_zen::document_chrome_fraction(&shell);
    let active = computed(active);
    let motion_shell = shell.clone();
    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .mt(move || px(4.0 * document_chrome()))
        .pb(move || px(46.0 * reading_progress()))
        .rounded(move || {
            px(if zen.get() {
                0.0
            } else {
                metric("paperRadius")
            })
        })
        .border(move || px(shell_border().0 * document_chrome()))
        .border_color(move || {
            color(if !zen.get() && active.get() {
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
        .child(workbench_switch_motion::content(content, move || {
            !zen.get() && !motion_shell.settings_active() && active.get()
        }))
        .child(workbench_chrome::active_pane_marker(shell, second))
}

fn groups(s: Rc<Shell>) -> AnyElement {
    if s.viewer.active.get() {
        return viewer::body(s).into_element();
    }
    if let Some(id) = s.results.active.get() {
        return results::body(s, id).into_element();
    }
    let down = s.split_down.get();
    let zen = s.zen;
    let second_active = s.second_active;
    // Changes to the tab list or split bookkeeping must not remount the
    // same view. Two panes can share a document id and backing text.
    let primary_document = computed({
        let shell = s.clone();
        move || shell.primary().map(|doc| (Rc::as_ptr(&doc), doc))
    });
    let second_document = computed({
        let shell = s.clone();
        move || shell.visible_split().map(|doc| (Rc::as_ptr(&doc), doc))
    });
    let primary = s.clone();
    let second = s.clone();
    splitter::groups(
        s,
        down,
        dynamic(move || {
            primary_document.get().map(|(_, doc)| {
                let content = if let Some(large) = &doc.large {
                    let path_shell = primary.clone();
                    let path_doc = doc.clone();
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(when(
                            {
                                let shell = path_shell.clone();
                                move || !zen.get() && !shell.is_bookshelf()
                            },
                            move || document_path_row(path_shell.clone(), path_doc.clone()),
                        ))
                        .child(large_file::viewer(
                            primary.clone(),
                            doc.clone(),
                            large.clone(),
                        ))
                        .into_element()
                } else {
                    editor(primary.clone(), doc, false).into_element()
                };
                document_paper(
                    primary.clone(),
                    false,
                    content,
                    move || !second_active.get(),
                    zen,
                )
            })
        }),
        move || {
            let second = second.clone();
            dynamic(move || {
                second_document.get().map(|(_, doc)| {
                    document_paper(
                        second.clone(),
                        true,
                        editor(second.clone(), doc, true),
                        move || second_active.get(),
                        zen,
                    )
                })
            })
        },
    )
}

pub(crate) fn view_shell(launch: &Launch) -> impl IntoElement + use<> {
    let startup = &launch.mode;
    let shell = Shell::new();
    let normal_start = matches!(startup, StartupMode::RestoreAll);
    let update_target = normal_start
        .then(|| shell.updates.recovery_target(&shell))
        .flatten();
    let update_window = update_target.as_ref().map(updates::RecoveryTarget::window);
    let recovery = session_recovery::start(&shell, launch, update_window);
    #[cfg(not(test))]
    let recovered = recovery.is_ok();
    #[cfg(not(test))]
    let claimed_update = update_target
        .as_ref()
        .filter(|_| recovery.as_ref().is_ok_and(|claimed| claimed.is_some()));
    if let Err(error) = recovery {
        shell.notice.set(crate::i18n::format(
            "shell.recoveryFailed",
            &[("error", &error)],
        ));
    }
    #[cfg(not(test))]
    taskbar::watch(&shell);
    match startup {
        StartupMode::TaskbarBlitz => {
            let blitz = shell.blitz.clone();
            spawn(async move {
                let _ = next_frame().await;
                blitz.open_internal();
            });
        }
        StartupMode::Explicit(request) => shell.open_launch_request(request),
        StartupMode::TabTransfer(token) => tab_handoff::receive(&shell, token),
        _ => {}
    }
    #[cfg(not(test))]
    {
        tab_handoff::install(&shell);
        shell.watch_open_file_locations();
        let hotkey = shell.clone();
        shell.blitz.install(move || {
            hotkey
                .preference(settings::BLITZ_SHORTCUT)
                .as_str()
                .unwrap_or(blitz::DEFAULT_SHORTCUT)
                .to_owned()
        });
        if !(normal_start
            && recovered
            && (shell.updates.present_install_result(&shell, claimed_update)
                || claimed_update.is_some_and(|target| {
                    shell.updates.present_interrupted_recovery(&shell, target)
                })))
        {
            if normal_start {
                shell.updates.watch_install_result(&shell);
            }
            shell.updates.watch_native(&shell);
            if shell
                .preference(settings::UPDATE_CHECK_ON_STARTUP)
                .as_bool()
                == Some(true)
            {
                shell.updates.check(&shell, true);
            }
        }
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
    let caption_scale = shell.settings.clone();
    let workspace = shell.clone();
    let search = shell.clone();
    let sidebar = shell.clone();
    let sidebar_icon = shell.clone();
    let sidebar_hint = shell.clone();
    let sidebar_name = shell.clone();
    let sidebar_command = shell.clone();
    let shelf_path = shell.clone();
    let shelf_switch = shell.clone();
    let modern_tab_bar = shell.clone();
    let modern = shell.clone();
    let preferences = shell.settings.clone();
    let panel = shell.panel;
    fullscreen_zen::animate_chrome(
        view().relative().flex_shrink_0(),
        &shell,
        fullscreen_zen::Chrome::Title,
    )
    .child(
        view()
            .element_ref(&focus_scope)
            .flex_row()
            .items_center()
            .h(px(metric("title")))
            .flex_shrink_0()
            .pr(move || px(window.title_bar().right.0 / window_metrics::ui_scale(&caption_scale)))
            .border_b(shell_border)
            .border_color(shell_divider)
            .test_id("texzi.frame.caption")
            .window_drag(true)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .on_layout(move |bounds: &Bounds<Points>| menu_bounds.set(Some(*bounds)))
                    .child(title_menu::anchored(shell.clone(), title_icon(preferences)))
                    .child(
                        view()
                            .w(move || {
                                px(workspace.title_workspace_slot() - 2.0 * TITLE_WORKSPACE_BUTTON)
                            })
                            .min_w(px(0.0))
                            .window_drag(false)
                            .child(workspace_menu::control(shell.clone())),
                    ),
            )
            .child(
                view()
                    .w(px(TITLE_WORKSPACE_BUTTON))
                    .flex_shrink_0()
                    .on_layout(move |bounds: &Bounds<Points>| quick_trigger.set(Some(*bounds)))
                    .window_drag(false)
                    .child(
                        icon_button(
                            COMMAND_ICON,
                            crate::i18n::registry_text("spotlight.title", SPOTLIGHT_LABEL),
                            TITLE_WORKSPACE_BUTTON,
                            18.0,
                        )
                        .style_when(
                            move || is_quick_panel(&panel.get()),
                            |style| style.bg(|| color("iris-soft")),
                        )
                        .on_press(move |_: &()| {
                            if is_quick_panel(&search.panel.get()) {
                                search.close_panel();
                            } else {
                                search.run("texzi.navigation.spotlight");
                            }
                        }),
                    ),
            )
            .child(
                view().flex_shrink_0().window_drag(false).child(
                    icon_button_base(TITLE_WORKSPACE_BUTTON)
                        .accessibility_label(move || {
                            Some(SharedString::from(sidebar_name.sidebar_action()))
                        })
                        .child(hints::with_label(
                            hints::Group::Title,
                            "sidebar-toggle",
                            move || sidebar_hint.sidebar_action(),
                            "texzi.sidebar.toggle",
                            || true,
                        ))
                        .child(crate::origami_icons::state_glyph(
                            "sidebar-toggle",
                            18.0,
                            move || !sidebar_icon.sidebar_actually_visible(),
                        ))
                        .style_when(
                            move || sidebar.sidebar_actually_visible(),
                            |style| style.text_color(|| color("iris")),
                        )
                        .on_press(move |_: &()| {
                            if is_quick_panel(&sidebar_command.panel.get_untracked()) {
                                sidebar_command.close_panel();
                            }
                            sidebar_command.run("texzi.sidebar.toggle");
                        }),
                ),
            )
            .child(
                view()
                    .relative()
                    .flex_1()
                    .min_w(px(TITLE_DRAG_MIN))
                    .h_full()
                    .justify_center()
                    .child(
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .child(frame_context::region(
                                shell.clone(),
                                view()
                                    .size_full()
                                    .window_drag(true)
                                    .test_id("texzi.frame.title"),
                            )),
                    )
                    .child(when(
                        {
                            let shell = shelf_path.clone();
                            move || shell.is_bookshelf() && !shell.bookshelf_path_row()
                        },
                        move || breadcrumbs::render_title(shelf_path.clone()),
                    )),
            )
            .child(when(
                {
                    let shell = shelf_switch.clone();
                    move || shell.is_bookshelf() && !shell.bookshelf_path_row()
                },
                move || {
                    bookshelf_controls(shelf_switch.clone()).accessibility_elements_hidden(
                        spotlight_covers_controls(shelf_switch.panel),
                    )
                },
            )),
    )
    .child(when(
        move || !modern.is_bookshelf(),
        move || tab_bar(modern_tab_bar.clone()),
    ))
}

fn bookshelf_controls(shell: Rc<Shell>) -> View {
    let width = shell.clone();
    view()
        .flex_row()
        .flex_shrink_0()
        .window_drag(false)
        .child(open_files_popup(shell.clone()))
        .child(workbench_chrome::split_control(shell.clone()).mr(px(4.0)))
        .child(when(
            move || !width.compact_menu(),
            move || workbench_layout_button(shell.clone()),
        ))
}

fn open_files_popup(shell: Rc<Shell>) -> impl IntoElement {
    nsh_base::menu()
        .focus_first_on_programmatic_open(true)
        .align(Align::End)
        .offset(px(5.0))
        .popup_class("w-[224px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(
            view()
                .size(px(TITLE_WORKSPACE_BUTTON))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .label(crate::i18n::text("shell.openFiles"))
                .child(shell_glyph(FILES_ICON, 18.0)),
        )
        .child(dynamic(move || {
            let documents = shell.docs.get();
            let active = shell.current().map(|doc| doc.id);
            let mut entries: Vec<_> = documents
                .into_iter()
                .map(|doc| {
                    let focus = shell.clone();
                    let id = doc.id;
                    let title = save_status::tab_accessibility_label(&shell, &doc);
                    let is_active = active == Some(id);
                    let icon = doc
                        .path
                        .with(|path| path.as_deref().map_or("open-docs", breadcrumbs::file_icon));
                    breadcrumbs::file_row(
                        icon,
                        tab_actions::file_list_title(&shell, &doc),
                        is_active,
                    )
                    .accessibility_label(title)
                    .on_select(move |_: &()| {
                        focus.focus_open_document(id);
                    })
                    .into_element()
                })
                .collect();
            if shell.settings_tab.get() != SettingsTab::Closed {
                let settings = shell.clone();
                entries.push(
                    breadcrumbs::file_row(
                        SETTINGS_ICON,
                        crate::i18n::text("common.settings").into(),
                        shell.settings_active(),
                    )
                    .accessibility_label(crate::i18n::text("common.settings"))
                    .on_select(move |_: &()| settings.show_settings())
                    .into_element(),
                );
            }
            let saved = shell.clone();
            entries.push(
                breadcrumbs::file_row("history", bookmarks::title().into(), false)
                    .accessibility_label(bookmarks::title())
                    .on_select(move |_: &()| {
                        saved.open_spotlight(QuickScope::All);
                        saved.palette_query.set(bookmarks::title().into());
                    })
                    .into_element(),
            );
            scroll().max_h(px(142.0)).child(
                view()
                    .w_full()
                    .p(px(breadcrumbs::MENU_PADDING))
                    .children(entries),
            )
        }))
}

fn title_icon(preferences: Rc<settings::Settings>) -> impl IntoElement {
    image(move || crate::palette_icons::badge(preferences.palette()))
        .w(px(20.0))
        .h(px(20.0))
        .accessible(false)
}

const COMPACT_BOOKSHELF_HEIGHT: f32 = 31.0;

#[derive(Clone, Copy, PartialEq)]
struct ActivityRailLayout {
    compact: bool,
    beside_height: f32,
    top: f32,
    bottom: f32,
}

impl ActivityRailLayout {
    fn header_inset(self) -> f32 {
        if self.beside_height > 0.0 {
            metric("rail")
        } else {
            0.0
        }
    }

    fn for_shell(shell: &Shell) -> Self {
        let height = shell.content_height();
        let compact = height < 286.0 || shell.content_width() < metric("compactBelow");
        let (slot, top, bottom) = if compact {
            (34.0, 1.0_f32, 2.0_f32)
        } else {
            (metric("rail"), 3.0, 4.0)
        };
        let second_row = if shell.bookshelf_path_row() {
            COMPACT_BOOKSHELF_HEIGHT
        } else if !shell.is_bookshelf() && shell.modern_tabs_second_row() {
            metric("tabTrack")
        } else {
            0.0
        };
        let after_primary = height - metric("title") - metric("status");
        let slots = 5.0 * slot;
        // At short heights the rail can share the second header row.
        let beside_height = if after_primary - second_row < slots + top + bottom {
            second_row
        } else {
            0.0
        };
        let remaining = (after_primary - second_row + beside_height - slots).max(0.0);
        let top = top.min(remaining);
        Self {
            compact,
            beside_height,
            top,
            bottom: bottom.min(remaining - top),
        }
    }
}

fn activity_bar(s: Rc<Shell>, rail: Memo<ActivityRailLayout>) -> impl IntoElement {
    let files = s.clone();
    let files_ref = s.library_launcher;
    let search = s.clone();
    let search_state = s.clone();
    let toolbox = s.clone();
    let toolbox_selection = s.clone();
    let settings = s.clone();
    let settings_selected = s.settings_tab;
    let blitz = s.blitz.clone();
    let compact = computed(move || rail.get().compact);
    let height = signal(0.0);
    fullscreen_zen::animate_chrome(
        view()
            .element_ref(&s.goto_line.chrome_focus())
            .relative()
            .w(px(metric("rail")))
            .flex_shrink_0()
            .items_center()
            .on_layout(move |bounds: &Bounds<Points>| height.set(bounds.size.height.0)),
        &s,
        fullscreen_zen::Chrome::Activity,
    )
    .pt(move || px(rail.get().top))
    .pb(move || px(rail.get().bottom))
    .child(activity_icon(
        None,
        "explorer",
        crate::i18n::text("titlemenu.explorer"),
        compact,
        Some(files_ref),
        {
            let s = s.clone();
            move || s.drawer().get() && s.panel.get() != "folder" && !s.toolbox_visible()
        },
        move || files.toggle_files(),
    ))
    .child(dynamic(move || {
        let label = if search_state.root.with(Option::is_some) {
            crate::i18n::text("shell.searchInFolder")
        } else {
            crate::i18n::text("shell.searchCurrentFile")
        };
        let panel = search_state.panel;
        let search = search.clone();
        activity_icon(
            None,
            SEARCH_ICON,
            label,
            compact,
            None,
            move || panel.get() == "folder",
            move || search.run("texzi.find.inFolder"),
        )
    }))
    .child(activity_icon(
        None,
        TOOLBOX_ICON,
        crate::i18n::text("titlemenu.textToolbox"),
        compact,
        None,
        move || toolbox_selection.toolbox_visible(),
        move || toolbox.toggle_toolbox(),
    ))
    .child(activity_icon(
        Some(blitz.clone()),
        "blitz-bolt",
        crate::i18n::text("framecontext.blitz"),
        compact,
        None,
        || false,
        move || blitz.open_editor(),
    ))
    .child(
        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .child(frame_context::region(
                s.clone(),
                view().size_full().test_id("texzi.frame.activity"),
            )),
    )
    .child(activity_icon(
        None,
        SETTINGS_ICON,
        crate::i18n::text("common.settings"),
        compact,
        None,
        move || settings_selected.get() == SettingsTab::Active,
        move || settings.show_settings(),
    ))
    .child(workbench_switch_motion::rail_indicator(s, rail, height))
}

fn activity_icon(
    capture: Option<Rc<blitz::Blitz>>,
    path: &'static str,
    label: &'static str,
    compact: Memo<bool>,
    anchor: Option<ElementRef>,
    selected: impl Fn() -> bool + Clone + 'static,
    activate: impl Fn() + 'static,
) -> impl IntoElement {
    let surface = selected.clone();
    let ink = selected.clone();
    view()
        .relative()
        .w(px(metric("rail")))
        .h(move || px(if compact.get() { 34.0 } else { metric("rail") }))
        .items_center()
        .justify_center()
        .child(
            nsh_base::button()
                .w(move || px(if compact.get() { 34.0 } else { 36.0 }))
                .h(move || px(if compact.get() { 34.0 } else { 36.0 }))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .accessibility_label(label)
                .child(hints::bubble(
                    hints::Group::Rail,
                    path,
                    label,
                    match path {
                        SETTINGS_ICON => "texzi.settings.open",
                        SEARCH_ICON => "texzi.find.inFolder",
                        _ => "",
                    },
                ))
                .child(dynamic(move || {
                    let size = if compact.get() {
                        21.0
                    } else {
                        metric("railIcon")
                    };
                    if path == "blitz-bolt" {
                        crate::origami_icons::duotone_glyph(path, size)
                    } else {
                        shell_glyph(path, size)
                    }
                }))
                .when(anchor.is_some(), |button| {
                    button.element_ref(&anchor.unwrap())
                })
                .bg(move || {
                    if surface() {
                        selected_surface()
                    } else {
                        rgba(0).into()
                    }
                })
                .transition_colors()
                .duration(workbench_switch_motion::rail_duration)
                .text_color(move || {
                    color(if ink() {
                        "selected-text"
                    } else {
                        "muted-readable"
                    })
                })
                .when(capture.is_some(), |b| {
                    let down = capture.unwrap();
                    let up = down.clone();
                    b.test_id("texzi.blitz.launch")
                        .on_press_down(move |_: &()| down.press_editor())
                        .on_press_up(move |_: &()| up.release_editor())
                })
                .selected(selected.clone())
                .on_press(move |_: &()| activate()),
        )
}

const SPLIT_ICON: &str = "split-view";
const OUTLINE_ICON: &str = "outline";
const FILES_ICON: &str = "open-docs";
const SEARCH_ICON: &str = "search";
const COMMAND_ICON: &str = "command";
const TOOLBOX_ICON: &str = "toolbox";
const SETTINGS_ICON: &str = "settings";
const CLOSE_ICON: &str = "close";
const SOURCE_ICON: &str = "source-mode";
const ADD_ICON: &str = "plus";
const CHEVRON_DOWN_ICON: &str = "chevron-down";

fn shell_glyph(id: &str, size: f32) -> nsh_core::element::Svg {
    crate::origami_icons::glyph(id, size)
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
    icon_button_base(target)
        .accessibility_label(label)
        .child(hints::bubble(
            hints::Group::Controls,
            path,
            label,
            match path {
                COMMAND_ICON => "texzi.navigation.spotlight",
                ADD_ICON => "texzi.file.new",
                _ => "",
            },
        ))
        .child(shell_glyph(path, glyph))
}

fn icon_button_base(target: f32) -> nsh_base::ButtonElement {
    nsh_base::button()
        .w(px(target))
        .h(px(target))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .app_class(CONTROL_STATES)
        .rounded(px(6.0))
}

fn file_sidebar(s: Rc<Shell>, compact: bool) -> impl IntoElement {
    file_sidebar_with_top(s, compact, || px(0.0))
}

fn file_sidebar_with_top(
    s: Rc<Shell>,
    compact: bool,
    top: impl Fn() -> Points + Clone + 'static,
) -> impl IntoElement {
    let drop = s.clone();
    let close = s.clone();
    let header = s.clone();
    let sidebar_mode = s.clone();
    // An editor overlay can change the panel without changing the sidebar.
    // Keep a visible toolbox mounted so its initial focus never replaces it.
    let folder_search = computed({
        let shell = s.clone();
        move || shell.folder_search_visible()
    });
    let width = s.sidebar_width;
    let toolbox_width = s.toolbox_width;
    let toolbox_active = computed({
        let shell = s.clone();
        move || shell.toolbox_sidebar_active()
    });
    let layout = s.clone();
    let max_width = move || {
        let width = layout.content_width() - if compact { metric("rail") } else { 0.0 };
        window_metrics::sidebar_width(width, f32::INFINITY, compact)
    };
    let layout_max = max_width.clone();
    let preference = computed({
        let shell = s.clone();
        move || shell.sidebar_preference()
    });
    let visible_width = move || preference.get().min(layout_max());
    let drag_start_width = visible_width.clone();
    let open = fullscreen_zen::visible_fraction(&s, fullscreen_zen::Chrome::Sidebar);
    let sidebar = fullscreen_zen::animate_chrome(view(), &s, fullscreen_zen::Chrome::Sidebar)
        .element_ref(&s.sidebar_host)
        .test_id("texzi.workspace.sidebar")
        .relative()
        .style_when(
            move || compact,
            move |style| {
                style
                    .absolute()
                    .left(px(metric("rail")))
                    .top(top.clone())
                    .bottom(px(0.0))
                    .z_index(2)
            },
        )
        .style_when(
            move || compact && border_width().0 <= 1.0,
            |style| {
                style.shadow([nsh_core::BoxShadow {
                    offset_x: px(4.0),
                    blur: px(14.0),
                    color: nsh_core::Color(0x00000025),
                    ..Default::default()
                }])
            },
        )
        .w(move || px(visible_width() * open()))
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
        .child(dynamic(move || {
            if folder_search.get() {
                return None;
            }
            if toolbox_active.get() {
                return Some(toolbox::sidebar_header(header.clone()).into_element());
            }
            if sidebar_mode.is_bookshelf() {
                return None;
            }
            let close = close.clone();
            Some(
                view()
                    .h(px(33.0))
                    .px(px(16.0))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(crate::i18n::text("titlemenu.explorer"))
                            .text_size(px(font_size("meta")))
                            .text_color(|| color("ink-2"))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(compact.then(|| {
                        icon_button(
                            CLOSE_ICON,
                            crate::i18n::text("shell.closeExplorer"),
                            22.0,
                            14.0,
                        )
                        .on_press(move |_: &()| {
                            close.close_navigation_drawer();
                            close.restore_editor_focus();
                        })
                    }))
                    .into_element(),
            )
        }))
        .child(dynamic(move || {
            if folder_search.get() {
                folder_search_panel(s.clone()).into_element()
            } else if s.toolbox_visible() {
                toolbox::panel(s.clone())
            } else {
                when(
                    {
                        let shell = s.clone();
                        move || shell.is_bookshelf()
                    },
                    {
                        let shell = s.clone();
                        move || bookshelf::sidebar(shell.clone(), compact)
                    },
                )
                .otherwise({
                    let shell = s.clone();
                    move || {
                        let shell = shell.clone();
                        view()
                            .flex_1()
                            .min_h(px(0.0))
                            .px(px(8.0))
                            .pb(px(8.0))
                            .child(dynamic(move || folder(shell.clone(), false)))
                    }
                })
                .into_element()
            }
        }))
        .child(dynamic(move || {
            // A panel switch retires this handle and its in-flight gesture.
            let toolbox = toolbox_active.get();
            let minimum = if toolbox {
                window_metrics::MIN_TOOLBOX_WIDTH
            } else {
                160.0
            };
            let label = if toolbox {
                crate::i18n::text("shell.resizeTextToolbox")
            } else {
                crate::i18n::text("shell.resizeExplorer")
            };
            let start = stored(0.0_f32);
            let visible = drag_start_width.clone();
            let limit = max_width.clone();
            nsh_base::resize_handle()
                .edge(nsh_base::HandleEdge::Trailing)
                .accessibility_label(label)
                .on_drag_start(move || {
                    start.replace(visible());
                })
                .on_drag_move(move |offset: &Points| {
                    let limit = limit();
                    let next = (start.get() + offset.0).clamp(minimum.min(limit), limit);
                    if next != preference.get_untracked().min(limit) {
                        if toolbox {
                            toolbox_width.set(Some(next));
                        } else {
                            width.set(next);
                        }
                    }
                })
        }));
    workspace_motion::drop_zone(drop, workspace_motion::DropTarget::Library, sidebar)
}

const TAB_CLOSE_GROUP: &str = "workbench-tab";

fn workbench_layout_button(shell: Rc<Shell>) -> impl IntoElement {
    let name = shell.clone();
    let icon = shell.clone();
    let state = shell.clone();
    icon_button_base(TITLE_WORKSPACE_BUTTON)
        .child(hints::with_label(
            hints::Group::Controls,
            "layout-switch",
            move || {
                if state.is_bookshelf() {
                    crate::i18n::text("shell.switchToModernLayout")
                } else {
                    crate::i18n::text("shell.switchToBookshelfLayout")
                }
            },
            "",
            || true,
        ))
        .accessibility_label(move || {
            Some(SharedString::from(if name.is_bookshelf() {
                crate::i18n::text("shell.switchToModernLayout")
            } else {
                crate::i18n::text("shell.switchToBookshelfLayout")
            }))
        })
        .child(crate::origami_icons::state_glyph(
            "layout-switch",
            18.0,
            move || icon.is_bookshelf(),
        ))
        .on_press(move |_: &()| shell.toggle_workbench_layout())
}

fn tab_close_button(
    shell: Rc<Shell>,
    label: &'static str,
    active: impl Fn() -> bool + 'static,
    close: impl Fn() + 'static,
) -> impl IntoElement {
    let active_shell = shell.clone();
    icon_button(CLOSE_ICON, label, 22.0, 14.0)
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

fn tab_ribbon(selected: impl Fn() -> bool + Clone + 'static) -> impl IntoElement {
    workbench_switch_motion::tab_accent(
        view()
            .absolute()
            .bottom(px(0.0))
            .left(px(10.0))
            .right(px(10.0))
            .h(px(metric("tabMark")))
            .rounded_full()
            .pointer_events(PointerEvents::None),
        selected,
        false,
    )
}

fn settings_tab_button(shell: Rc<Shell>, shelf: bool) -> View {
    let settings_tab = shell.settings_tab;
    let open = shell.clone();
    let close = shell.clone();
    let lock_state = shell.clone();
    let focused = shell.settings_view.clone();
    let blurred = focused.clone();
    let tab_focus = element_ref();
    tab_focus.on_focus_in(move || focused.set_tab_focused(true));
    tab_focus.on_focus_out(move || blurred.set_tab_focused(false));
    let target = tab_actions::Target::Settings;
    let locked = computed(move || lock_state.tab_actions.locked(target));
    view()
        .relative()
        .group_named(TAB_CLOSE_GROUP)
        .h(px(if shelf {
            bookshelf::ROW_HEIGHT
        } else {
            metric("tab")
        }))
        .rounded(px(if shelf { 7.0 } else { metric("tabRadius") }))
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .pr(px(6.))
        .when(shelf, bookshelf::clear_corners)
        .bg(move || {
            if settings_tab.get() == SettingsTab::Active {
                current_color("tab-active-bg")
            } else {
                Hsla::from(rgba(0))
            }
        })
        .transition_colors()
        .duration(workbench_switch_motion::tab_duration)
        .child(
            nsh_base::button()
                .when(shelf, |b| b.flex_1().min_w(px(0.)).justify_start())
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
                .accessibility_label(crate::i18n::text("shell.settingsTab"))
                .element_ref(&tab_focus)
                .selected(move || settings_tab.get() == SettingsTab::Active)
                .on_press(move |_: &()| {
                    if !open.handoff_pending.get() {
                        open.show_settings();
                    }
                })
                .child(shell_glyph(SETTINGS_ICON, if shelf { 15.0 } else { 14.0 }))
                .child(
                    text(crate::i18n::text("common.settings")).text_size(px(font_size("label"))),
                ),
        )
        .child(when(locked, tab_actions::lock_badge))
        .child(when(
            move || !locked.get(),
            move || {
                let close = close.clone();
                tab_close_button(
                    shell.clone(),
                    crate::i18n::text("shell.closeSettingsTab"),
                    move || settings_tab.get() == SettingsTab::Active,
                    move || tab_actions::request_close(&close, target),
                )
            },
        ))
        .child(if shelf {
            bookshelf::selection_accent(move || settings_tab.get() == SettingsTab::Active)
                .into_element()
        } else {
            tab_ribbon(move || settings_tab.get() == SettingsTab::Active).into_element()
        })
}

fn document_tab(s: Rc<Shell>, tab_document: Rc<Document>) -> View {
    let tab_name_shell = s.clone();
    let active = s.active;
    let result_active = s.results.active;
    let viewing = s.viewer.active;
    let settings_tab = s.settings_tab;
    let tab = s.clone();
    let close = s.clone();
    let id = tab_document.id;
    let lock_state = s.clone();
    let target = tab_actions::Target::Document(id);
    let locked = computed(move || lock_state.tab_actions.locked(target));
    let tab_label = tab_document.clone();
    let tab_kind = tab_document.clone();
    let tab_name = tab_document.clone();
    view()
        .relative()
        .group_named(TAB_CLOSE_GROUP)
        .h(px(metric("tab")))
        .rounded(px(metric("tabRadius")))
        .border(shell_border)
        .border_color(move || {
            if active.get() == id
                && settings_tab.get() != SettingsTab::Active
                && !viewing.get()
                && result_active.get().is_none()
            {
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
            if active.get() == id
                && settings_tab.get() != SettingsTab::Active
                && !viewing.get()
                && result_active.get().is_none()
            {
                current_color("tab-active-bg")
            } else {
                Hsla::from(rgba(0))
            }
        })
        .transition_colors()
        .duration(workbench_switch_motion::tab_duration)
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
                        if active.get() == id
                            && settings_tab.get() != SettingsTab::Active
                            && !viewing.get()
                            && result_active.get().is_none()
                        {
                            "selected-text"
                        } else {
                            "ink-1"
                        },
                    )
                })
                .accessibility_label(move || {
                    Some(SharedString::from(save_status::tab_accessibility_label(
                        &tab_name_shell,
                        &tab_label,
                    )))
                })
                .selected(move || {
                    active.get() == id
                        && settings_tab.get() != SettingsTab::Active
                        && !viewing.get()
                        && result_active.get().is_none()
                })
                .child(dynamic(move || {
                    let current = &tab_kind;
                    if current.large.is_some() || current.source.disk_len() >= LARGE_BYTES {
                        Some(
                            large_file_chip(crate::i18n::text("shell.largeFile").into())
                                .into_element(),
                        )
                    } else {
                        current.path.with(|path| {
                            path.as_deref()
                                .and_then(file_kind)
                                .map(|kind| file_type_chip(kind).into_element())
                        })
                    }
                }))
                .child(tab_actions::document_tab_title(s.clone(), tab_name, false))
                .child(when(
                    move || save_status::is_dirty(&tab_document),
                    || {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .flex_shrink_0()
                            .app_class("rounded-full")
                            .bg(|| color("apricot"))
                    },
                ))
                .on_press(move |_: &()| tab.press_primary_tab(id)),
        )
        .child(when(locked, tab_actions::lock_badge))
        .child(when(
            move || !locked.get(),
            move || {
                let close = close.clone();
                tab_close_button(
                    close.clone(),
                    crate::i18n::text("shell.closeThisTab"),
                    move || {
                        active.get() == id
                            && settings_tab.get() != SettingsTab::Active
                            && !viewing.get()
                            && result_active.get().is_none()
                    },
                    move || tab_actions::request_close(&close, target),
                )
            },
        ))
        .child(tab_ribbon(move || {
            active.get() == id
                && settings_tab.get() != SettingsTab::Active
                && !viewing.get()
                && result_active.get().is_none()
        }))
}

// A pointer scrim alone leaves underlying controls reachable by retained UIA
// providers. Keep the title toggle and Spotlight itself outside these subtrees.
fn spotlight_covers_controls(panel: Signal<String>) -> impl Fn() -> bool {
    move || panel.with(|mode| mode == SPOTLIGHT_PANEL)
}

fn tab_bar(s: Rc<Shell>) -> impl IntoElement {
    let new_tab = s.clone();
    let split_tab = s.clone();
    let split_in_tabs = s.clone();
    let layout = s.clone();
    let expanded = s.clone();
    let inset = s.clone();
    let compact = s.clone();
    let left = s.clone();
    let right = s.clone();
    view()
        .element_ref(&s.goto_line.chrome_focus())
        .accessibility_elements_hidden(spotlight_covers_controls(s.panel))
        .h(px(metric("tabTrack")))
        .flex_shrink_0()
        .items_center()
        .flex_row()
        .pl(move || px(ActivityRailLayout::for_shell(&inset).header_inset()))
        .window_drag(false)
        .style_when(
            move || !expanded.modern_tabs_second_row(),
            |style| {
                let left = left.clone();
                let right = right.clone();
                style
                    .absolute()
                    .pointer_events(PointerEvents::BoxNone)
                    .top_0()
                    .left(move || px(TITLE_ICON_WIDTH + left.title_workspace_slot()))
                    .right(move || {
                        px(right.window.title_bar().right.0
                            / window_metrics::ui_scale(&right.settings)
                            + TITLE_DRAG_MIN)
                    })
                    .h(px(metric("title")))
            },
        )
        .child(tab_actions::modern_tab_strip(
            s.clone(),
            workbench_tabs(s, false),
        ))
        .child(
            icon_button(
                ADD_ICON,
                crate::i18n::text("shell.newTab"),
                TITLE_WORKSPACE_BUTTON,
                18.0,
            )
            .ml(px(4.0))
            .on_press(move |_: &()| new_tab.run("texzi.file.new")),
        )
        .child(when(
            move || !compact.compact_menu(),
            move || workbench_layout_button(layout.clone()),
        ))
        .child(when(
            move || split_in_tabs.settings_active(),
            move || workbench_chrome::split_control(split_tab.clone()).mr(px(4.0)),
        ))
}

fn workbench_tabs(shell: Rc<Shell>, shelf: bool) -> impl IntoElement {
    use tab_actions::{Row, Target};
    let order = shell.clone();
    each(
        move || tab_actions::rows(&order),
        |row| *row,
        move |row, _| {
            let document = computed({
                let shell = shell.clone();
                move || {
                    let Row::Document(id) = row.get() else {
                        return None;
                    };
                    shell.docs.with(|docs| {
                        docs.iter()
                            .find(|doc| doc.id == id)
                            .map(|doc| (Rc::as_ptr(doc), doc.clone()))
                    })
                }
            });
            let pair = computed({
                let shell = shell.clone();
                move || {
                    let Row::Document(id) = row.get() else {
                        return None;
                    };
                    let second = if shelf
                        && shell
                            .shelf_pair
                            .get()
                            .is_some_and(|pair| pair.primary == id)
                    {
                        shell.split.get()
                    } else if !shelf && shell.active.get() == id {
                        shell.visible_split()
                    } else {
                        None
                    };
                    second.map(|doc| (Rc::as_ptr(&doc), doc))
                }
            });
            let shell = shell.clone();
            let slot = shelf
                .then(|| bookshelf::row_slot(shell.clone(), row.get_untracked()))
                .flatten();
            let content = dynamic(move || {
                if let Row::Results(id) = row.get() {
                    return Some(
                        results::tab(shell.clone(), id, shelf)
                            .when(shelf, bookshelf::clear_corners)
                            .into_element(),
                    );
                }
                let Row::Document(id) = row.get() else {
                    let button = settings_tab_button(shell.clone(), shelf);
                    return Some(
                        tab_actions::decorate(shell.clone(), Target::Settings, button)
                            .into_element(),
                    );
                };
                let (_, doc) = document.get()?;
                if let Some((_, second)) = pair.get() {
                    return Some(if shelf {
                        split_tabs::render_shelf(shell.clone(), doc, second).into_element()
                    } else {
                        split_tabs::render(shell.clone(), doc, second).into_element()
                    });
                }
                let button = if shelf {
                    bookshelf::card(shell.clone(), doc)
                } else {
                    document_tab(shell.clone(), doc)
                };
                Some(
                    tab_actions::decorate(shell.clone(), Target::Document(id), button)
                        .into_element(),
                )
            });
            match slot {
                Some(slot) => slot.child(content).into_element(),
                None => content.into_element(),
            }
        },
    )
}

fn restore_sidebar_after_resize(shell: Rc<Shell>) {
    let panel = shell.panel.get_untracked();
    let epoch = shell.goto_line.focus_epoch();
    let source = shell.current();
    let owner = shell.owner;
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if shell.modal.get()
                || shell.keep_normal_navigation_drawer()
                || shell.goto_line.focus_epoch() != epoch
                || shell.panel.get_untracked() != panel
                || shell.current().as_ref().map(Rc::as_ptr) != source.as_ref().map(Rc::as_ptr)
                || shell.window.state().is_some_and(|window| !window.focused)
            {
                return;
            }
            #[cfg(not(test))]
            if let Some(host) = shell.draft_dialog_host.node()
                && run_on_main_thread(move || nsh_platform_windows::focused_text_menu_target(host))
                    .await
                    .ok()
                    .flatten()
                    .is_some()
            {
                return;
            }
            if shell.keep_normal_navigation_drawer()
                || shell.goto_line.focus_epoch() != epoch
                || shell.panel.get_untracked() != panel
            {
                return;
            }
            if panel == "folder" && shell.folder_search_input.node().is_some() {
                shell.folder_search_input.focus();
            } else if panel.is_empty() && shell.library_launcher.node().is_some() {
                shell.library_launcher.focus();
            } else {
                shell.focus_active_page();
            }
        });
    });
}

fn compact_bookshelf_row(shell: Rc<Shell>, rail: Memo<ActivityRailLayout>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .accessibility_elements_hidden(spotlight_covers_controls(shell.panel))
        .h(px(COMPACT_BOOKSHELF_HEIGHT))
        .flex_shrink_0()
        .pl(move || px(8.0 + rail.get().header_inset()))
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .child(breadcrumbs::render(shell.clone())),
        )
        .child(bookshelf_controls(shell))
}

fn render_shell(s: Rc<Shell>) -> impl IntoElement {
    s.blitz.bind_workbench(&s);
    hints::install();
    hints::install_keys(&s.settings);
    let preferences = s.settings.clone();
    crate::origami::install_workbench(preferences, s.root);
    s.bind_writing_focus_anchor(s.library_launcher);
    s.bind_writing_focus_anchor(s.folder_search_input);
    let sidebar_focus = s.sidebar_focus;
    s.sidebar_host.on_focus_in(move || sidebar_focus.set(true));
    s.sidebar_host
        .on_focus_out(move || sidebar_focus.set(false));
    let toolbar = s.clone();
    let compact_shelf = s.clone();
    let shelf_strip = s.clone();
    let rail = computed({
        let s = s.clone();
        move || ActivityRailLayout::for_shell(&s)
    });
    let side = s.clone();
    let compact_side = s.clone();
    let activity = s.clone();
    let rail_overlap = computed({
        let shell = s.clone();
        move || {
            // Bookshelf's second row stays in layout until the Zen handoff.
            if shell.zen.get() || (shell.zen_window.changing.get() && !shell.is_bookshelf()) {
                0.0
            } else {
                rail.get().beside_height
            }
        }
    });
    let content = s.clone();
    let preferences_page = s.clone();
    let settings_tab = s.settings_tab;
    let settings_pane = s.settings_pane;
    let settings_group_focus = element_ref();
    let settings_group = s.clone();
    settings_group_focus.on_focus_in(move || {
        if settings_group.settings_pane.get().is_some() {
            settings_group.leave_editor_document(None);
            settings_group.settings_tab.set(SettingsTab::Active);
        }
    });
    let settings_size = signal(None::<Size<Points>>);
    let stack_settings_categories = computed(move || {
        settings_pane.get().is_some()
            || settings_size
                .with(|size| size.is_none_or(|size| size.width.0 < metric("settingsStackBelow")))
    });
    let narrow = signal(true);
    let editor_width = signal(None::<Points>);
    let layout = s.clone();
    let compact_menus = stored(layout.compact_menu());
    let was_drawer = stored(window_metrics::sidebar_is_drawer(layout.content_width()));
    effect(move || {
        let width = layout.content_width();
        let compact = layout.compact_menu();
        let drawer = window_metrics::sidebar_is_drawer(width);
        if !layout.keep_normal_navigation_drawer() {
            let old_drawer = was_drawer.replace(drawer);
            if old_drawer != drawer {
                let had_focus = layout.sidebar_focus.get_untracked();
                if old_drawer {
                    layout.compact_drawer.set(false);
                } else if had_focus && layout.sidebar.get_untracked() {
                    layout.compact_drawer.set(true);
                }
                if had_focus {
                    restore_sidebar_after_resize(layout.clone());
                }
            }
        }
        if (compact_menus.replace(compact) != compact || layout.zen.get())
            && (layout.open_title_menu.get_untracked().is_some()
                || layout.title_menu_target.get_untracked().is_some())
        {
            title_menu::dismiss(&layout);
        }
    });
    let panels = s.clone();
    let quick = s.clone();
    // Remount only when the presentation changes. Reading the settings
    // object here through compact_menu inside dynamic would discard the
    // focused command input on every inline preference change.
    let quick_layout = s.clone();
    let compact_quick = computed(move || quick_layout.compact_menu());
    let status_shell = s.clone();
    let zen_footer = s.clone();
    let drop_shell = s.clone();
    let tab_focus = s.clone();
    let zen = s.zen;
    let zen_notice = s.notice;
    let workbench_focused = signal(false);
    let quick_trigger = signal(None::<Bounds<Points>>);
    let menu_bounds = signal(None::<Bounds<Points>>);
    s.draft_dialog_host
        .on_focus_in(move || workbench_focused.set(true));
    s.draft_dialog_host
        .on_focus_out(move || workbench_focused.set(false));
    let caption_layout = caption_art::bind(&s);
    let drop_layout = workspace_motion::bind_drop_admission(&s);
    let workspace = view()
        .flex_row()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .mt(move || px(rail_overlap.get()))
        .child(when(
            {
                let s = side.clone();
                move || {
                    !window_metrics::sidebar_is_drawer(s.content_width())
                        && s.sidebar_actually_visible()
                }
            },
            move || {
                let side = side.clone();
                crate::i18n::chrome(move || file_sidebar(side.clone(), false))
            },
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    view()
                        .relative()
                        .flex_1()
                        .min_h(px(0.0))
                        .element_ref(&s.tab_drag.body)
                        .style_when(
                            move || settings_pane.get() == Some(tab_drag::Edge::Left),
                            |layout| layout.flex_row_reverse(),
                        )
                        .style_when(
                            move || settings_pane.get() == Some(tab_drag::Edge::Right),
                            |layout| layout.flex_row(),
                        )
                        .style_when(
                            move || settings_pane.get() == Some(tab_drag::Edge::Top),
                            |layout| layout.flex_col_reverse(),
                        )
                        .gap(move || {
                            px(if settings_pane.get().is_some() {
                                4.0
                            } else {
                                0.0
                            })
                        })
                        .child(
                            view()
                                .size_full()
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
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
                                    move || {
                                        settings_pane.get().is_none()
                                            && settings_tab.get() == SettingsTab::Active
                                    },
                                    |style| style.invisible(),
                                )
                                .style_when(
                                    move || settings_pane.get().is_some(),
                                    |style| style.w(auto()).h(auto()).flex_1(),
                                )
                                .child(dynamic(move || groups(content.clone()))),
                        )
                        // Keep the native scroller alive until the settings tab closes.
                        .child(when(
                            move || settings_tab.get() != SettingsTab::Closed,
                            move || {
                                let categories = preferences_page.settings_view.clone();
                                let settings_opacity =
                                    workbench_switch_motion::content_opacity(move || {
                                        settings_tab.get() == SettingsTab::Active
                                    });
                                // The document layout has different sidebars. Keep the last
                                // settings viewport while hidden so it cannot clamp the scroll.
                                let retained_size = move || {
                                    (settings_pane.get().is_none()
                                        && settings_tab.get() == SettingsTab::Inactive)
                                        .then(|| settings_size.get())
                                        .flatten()
                                };
                                view()
                                    .element_ref(&settings_group_focus)
                                    .test_id("texzi.settings.paper")
                                    .absolute()
                                    .top(px(metric("splitGap")))
                                    .left(px(metric("splitGap")))
                                    .right(px(metric("splitGap")))
                                    .bottom(px(metric("splitGap")))
                                    .w(move || {
                                        retained_size()
                                            .map_or(Length::from(auto()), |size| size.width.into())
                                    })
                                    .h(move || {
                                        retained_size()
                                            .map_or(Length::from(auto()), |size| size.height.into())
                                    })
                                    .on_layout(move |bounds: &Bounds<Points>| {
                                        if (settings_tab.get_untracked() == SettingsTab::Active
                                            || settings_pane.get_untracked().is_some())
                                            && settings_size.get_untracked() != Some(bounds.size)
                                        {
                                            settings_size.set(Some(bounds.size));
                                        }
                                    })
                                    .min_h(px(0.0))
                                    .style_when(
                                        move || !stack_settings_categories.get(),
                                        |style| style.flex_row(),
                                    )
                                    .rounded(px(metric("paperRadius")))
                                    .style_when(
                                        move || {
                                            settings_pane.get().is_none()
                                                && settings_tab.get() != SettingsTab::Active
                                        },
                                        |style| style.invisible(),
                                    )
                                    .style_when(
                                        move || settings_pane.get().is_some(),
                                        |style| {
                                            style
                                                .relative()
                                                .top_0()
                                                .bottom_0()
                                                .left_0()
                                                .right_0()
                                                .flex_1()
                                                .min_w(px(0.0))
                                        },
                                    )
                                    .border(shell_border)
                                    .border_color(shell_divider)
                                    .bg(|| color("paper"))
                                    .overflow_hidden()
                                    .child(dynamic(move || {
                                        settings_view::sidebar(
                                            categories.clone(),
                                            stack_settings_categories.get(),
                                        )
                                    }))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .min_h(px(0.0))
                                            .bind_opacity(&settings_opacity)
                                            .on_layout(move |bounds: &Bounds<Points>| {
                                                let compact = bounds.size.width.0
                                                    < metric("settingsStackBelow");
                                                if narrow.get_untracked() != compact {
                                                    narrow.set(compact);
                                                }
                                            })
                                            .child(settings_view::content(
                                                preferences_page.settings.clone(),
                                                preferences_page.settings_view.clone(),
                                                preferences_page.root,
                                                narrow,
                                                Some(preferences_page.clone()),
                                            )),
                                    )
                            },
                        )),
                )
                .child(dynamic(move || {
                    (!is_quick_panel(&panels.panel.get()))
                        .then(|| panel(panels.clone()))
                        .flatten()
                })),
        );
    let preferences = s.settings.clone();
    let ui = computed(move || window_metrics::ui_scale(&preferences));
    crate::origami::mica_shell(view())
        .element_ref(&s.draft_dialog_host)
        .relative()
        .flex_shrink_0()
        .w(move || relative(1.0 / ui.get()))
        .h(move || relative(1.0 / ui.get()))
        .transform_origin(nsh_core::TransformOrigin {
            x: relative(0.),
            y: relative(0.),
            z: px(0.),
        })
        .scale_x(move || ui.get())
        .scale_y(move || ui.get())
        .text_color(|| color("ink-1"))
        .text_size(px(font_size("bodyUI")))
        .style_when(move || zen.get(), |style| style.bg(|| color("paper")))
        .on_layout(move |bounds: &Bounds<Points>| {
            caption_layout(bounds);
            drop_layout(bounds);
        })
        .on_file_drop(move |event: &FileDropEvent| {
            drop_shell.open_dropped(&event.uris);
        })
        .on_key_down(move |event: &KeyEvent| {
            if event.key.as_ref() == "Tab" {
                tab_focus.goto_line.advance_focus();
            }
        })
        .child(when(
            move || !zen.get(),
            move || {
                let toolbar = toolbar.clone();
                crate::i18n::chrome(move || title_bar(toolbar.clone(), quick_trigger, menu_bounds))
            },
        ))
        .child(when(
            move || !zen.get() && compact_shelf.bookshelf_path_row(),
            move || compact_bookshelf_row(shelf_strip.clone(), rail),
        ))
        .child(
            view()
                .relative()
                .flex_row()
                .flex_1()
                // Include the compact drawer header, which is outside the tab list.
                .accessibility_elements_hidden(spotlight_covers_controls(s.panel))
                // The second header row keeps its own layout and reserves the
                // left gutter. Only the activity rail occupies that gutter.
                .mt(move || px(-rail_overlap.get()))
                .style_when(
                    move || rail_overlap.get() > 0.0,
                    |style| style.pointer_events(PointerEvents::BoxNone),
                )
                .child(when(
                    move || !zen.get(),
                    move || {
                        let activity = activity.clone();
                        crate::i18n::chrome(move || activity_bar(activity.clone(), rail))
                    },
                ))
                .child(workspace)
                .child(when(
                    {
                        let shell = compact_side.clone();
                        move || {
                            window_metrics::sidebar_is_drawer(shell.content_width())
                                && shell.sidebar_actually_visible()
                        }
                    },
                    move || {
                        file_sidebar_with_top(compact_side.clone(), true, move || {
                            px(rail_overlap.get())
                        })
                    },
                )),
        )
        .child(when(
            move || !zen.get(),
            move || {
                let status_shell = status_shell.clone();
                crate::i18n::chrome(move || status_bar(status_shell.clone()))
            },
        ))
        .child(when(move || zen.get(), {
            let shell = s.clone();
            move || fullscreen_zen::exit_pill(shell.clone())
        }))
        .child(viewer::overlay(s.clone()))
        .child(notifications::layer(s.clone()))
        .child(tab_drag::preview(s.clone()))
        .child(workspace_motion::drop_feedback(s.clone()))
        .child(goto_line::overlay(s.clone()))
        .child(compare_docs::view(s.clone()))
        .child(file_actions::rename_overlay(s.clone()))
        .child(when(
            move || zen.get(),
            move || zen_count::footer(zen_footer.clone()),
        ))
        .child(when(
            move || zen.get() && zen_notice.with(|s| s == NO_PAGED_PREVIEW),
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
                                text(crate::i18n::text("framecontext.zenMode"))
                                    .text_size(px(font_size("meta")))
                                    .text_color(|| color("iris")),
                            )
                            .child(
                                text(localized_status(NO_PAGED_PREVIEW))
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
            let spotlight = mode == SPOTLIGHT_PANEL;
            let card = overlay()
                .absolute()
                .top(px(metric("spotTop")))
                .left(move || px((position.content_width() - position.quick_panel_width().0) / 2.0))
                .w(move || width.quick_panel_width())
                .z_index(3)
                .window_drag(false)
                .when(!spotlight, |card| {
                    card.on_press_outside(move |point: &Point<Points>| {
                        // The toolbar commands handle their own dismissal on release.
                        let title_command = !zen.get()
                            && [quick_trigger, menu_bounds].into_iter().any(|bounds| {
                                bounds
                                    .with(|frame| frame.is_some_and(|frame| frame.contains(point)))
                            });
                        if !title_command {
                            outside.close_quick_on_press_outside(point, workbench_focused);
                        }
                    })
                })
                .child(spotlight::quick_panel(
                    quick.clone(),
                    &mode,
                    compact_quick.get(),
                ));
            Some(if spotlight {
                let enter = animated_value(if nsh_core::element::reduce_motion() {
                    1.0
                } else {
                    0.0
                });
                if !nsh_core::element::reduce_motion() {
                    enter.timing(
                        1.0,
                        150.0,
                        nsh_core::element::Easing::Bezier(0.22, 1.0, 0.36, 1.0),
                    );
                }
                let y = enter.interpolate(&[0.0, 1.0], &[-6.0, 0.0]);
                let zoom = enter.interpolate(&[0.0, 1.0], &[0.985, 1.0]);
                view()
                    .test_id("texzi.spotlight.sheet")
                    .bind_opacity(&enter)
                    .absolute()
                    .inset(px(0.0))
                    .z_index(20)
                    .child(spotlight::scrim(quick.clone()))
                    .child(card.bind_translate_y(&y).bind_scale(&zoom))
                    .into_element()
            } else {
                card.into_element()
            })
        }))
}

const LARGE_SOURCE_NO_HIGHLIGHT: &str = "大文件 · 无高亮";
const LARGE_SOURCE_NO_WRAP: &str = "已暂停自动换行";
const LARGE_IMPORT_COMPLETE: &str = "大文件加载完成 · 可编辑";
const SAME_DOCUMENT_SPLIT_NOTICE: &str = "同一文档已拆分为两个独立视图，共享正文与撤销历史";
const STATUS_INSET: f32 = 12.0;

fn localized_status(message: &str) -> &str {
    match message {
        NO_PAGED_PREVIEW => crate::i18n::text("shell.noPreview"),
        goto_line::STALE_TARGET => crate::i18n::text("goto.expired"),
        SAME_DOCUMENT_SPLIT_NOTICE => crate::i18n::text("shell.splitViews"),
        LARGE_IMPORT_COMPLETE => crate::i18n::text("shell.largeComplete"),
        LARGE_SOURCE_NO_HIGHLIGHT => crate::i18n::text("shell.largeNoHighlight"),
        LARGE_SOURCE_NO_WRAP => crate::i18n::text("shell.largeNoWrap"),
        text_transform_panel::UNDO_NOTICE => crate::i18n::text("shell.undoTransform"),
        _ => message,
    }
}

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
        [
            "失败",
            "未能",
            "无法",
            "错误",
            "failed",
            "Failed",
            "Cannot ",
            "Could not ",
            "Error",
        ]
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
    let message = localized_status(&message).to_owned();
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
            crate::i18n::format("shell.archived", &[("state", &large.status())])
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
            document.compact_menu().then(|| {
                format!(
                    "{} · {}",
                    localized_status(LARGE_SOURCE_NO_HIGHLIGHT),
                    localized_status(LARGE_SOURCE_NO_WRAP)
                )
            })
        } else if doc.source_editor_laid_out.get() {
            doc.reference
                .api::<EditorApi>()
                .and_then(|editor| editor.first_highlight_limit_line())
                .map(|_| crate::i18n::text("shell.longLinePartialHighlighting").to_owned())
        } else {
            None
        };
        if let Some(hints) = hints {
            return if important(&message) {
                (format!("{message} · {hints}"), tone)
            } else if import_complete {
                (
                    format!("{hints} · {}", localized_status(LARGE_IMPORT_COMPLETE)),
                    "warning-fg",
                )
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
    fullscreen_zen::animate_chrome(
        view()
            .element_ref(&shell.goto_line.chrome_focus())
            .accessibility_elements_hidden(spotlight_covers_controls(shell.panel))
            .h(px(metric("status")))
            .flex_shrink_0()
            .flex_row()
            .items_center(),
        &shell,
        fullscreen_zen::Chrome::Status,
    )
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
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .h_full()
            .child(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .child(frame_context::region(
                        shell.clone(),
                        view().size_full().test_id("texzi.frame.status"),
                    )),
            )
            .gap(move || {
                px(if message_layout.compact_menu() {
                    4.0
                } else {
                    8.0
                })
            })
            .child(save_status::primary(shell.clone()))
            .child(updates::badge(shell.clone()))
            .child(notifications::status_badge(shell.notifications.clone()))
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
                fields = fields
                    .child(text(localized_status(LARGE_SOURCE_NO_HIGHLIGHT)).number_of_lines(1));
                fields =
                    fields.child(text(localized_status(LARGE_SOURCE_NO_WRAP)).number_of_lines(1));
            }
            fields = fields.child(
                center_action(nsh_base::button())
                    .element_ref(&anchor)
                    .accessibility_label(crate::i18n::text("shell.documentIndentWidth"))
                    .disabled(shell.settings_active())
                    .child(
                        text(move || {
                            crate::i18n::format(
                                "document.spaces",
                                &[("count", &label_shell.tab_size(&label_doc))],
                            )
                        })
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
    matches!(mode, "files" | SPOTLIGHT_PANEL)
}

#[derive(Clone, Copy)]
struct FileKind {
    label: &'static str,
    foreground: &'static str,
    surface: &'static str,
    tree_icon: Option<&'static str>,
}

fn file_kind(path: &Path) -> Option<FileKind> {
    // SVG is an image in file lists even though its source uses XML highlighting.
    let extension = path.extension().and_then(|ext| ext.to_str());
    if !extension.is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        && let Some(kind) = source_highlight::identify(path)
    {
        let (foreground, surface, tree_icon) = if kind.badge == "MD" {
            ("selected-text", "selected-bg", "markdown-doc")
        } else {
            ("warning-fg", "apricot-soft", "file-code")
        };
        return Some(FileKind {
            label: kind.badge,
            foreground,
            surface,
            tree_icon: Some(tree_icon),
        });
    }
    let (label, foreground, surface) = match extension?.to_ascii_lowercase().as_str() {
        "txt" => ("TXT", "ink-2", "paper-subtle"),
        "png" => ("PNG", "success-fg", "paper-subtle"),
        "svg" => ("SVG", "success-fg", "paper-subtle"),
        "jpg" | "jpeg" => ("JPG", "success-fg", "paper-subtle"),
        _ => return None,
    };
    Some(FileKind {
        label,
        foreground,
        surface,
        tree_icon: None,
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
    workspace: &Path,
    policy: &crate::quick_open::Policy,
    remaining: &mut usize,
    reads: &mut usize,
    root: &Path,
    expanded: &[PathBuf],
    depth: usize,
    rows: &mut Vec<TreeEntry>,
    errors: &mut Vec<String>,
) {
    if depth > 24 || rows.len() >= 1000 {
        errors.push(crate::i18n::text("shell.folderDisplayLimitReachedCollapseAndRetry").into());
        return;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(e) => {
            errors.push(format!("{}：{e}", root.display()));
            return;
        }
    };
    let available = policy.limits.max_entries.saturating_sub(*reads);
    let mut entries = entries
        .take(available + 1)
        .filter_map(|entry| {
            *reads += 1;
            if *reads > policy.limits.max_entries {
                errors.push(
                    crate::i18n::text("shell.folderDisplayLimitReachedCollapseAndRetry").into(),
                );
                return None;
            }
            match entry {
                Ok(e) => e
                    .path()
                    .strip_prefix(workspace)
                    .is_ok_and(|p| !policy.excludes(p))
                    .then_some(e),
                Err(e) => {
                    errors.push(e.to_string());
                    None
                }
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
            errors.push(crate::i18n::text("shell.showingTheFirst1000000Items").into());
            break;
        }
        let path = entry.path();
        let kind = entry.file_type().ok();
        let directory = kind.is_some_and(|t| t.is_dir());
        if kind.is_some_and(|t| t.is_file()) {
            if *remaining == 0 {
                errors
                    .push(crate::i18n::text("shell.folderScanLimitReachedSomeWereOmitted").into());
                break;
            }
            *remaining -= 1;
        }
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
                errors.push(crate::i18n::format(
                    "scan.link",
                    &[("path", &path.display())],
                ));
            } else {
                tree_rows(
                    workspace,
                    policy,
                    remaining,
                    reads,
                    &path,
                    expanded,
                    depth + 1,
                    rows,
                    errors,
                );
            }
        }
    }
}
fn failed_workspace(shell: Rc<Shell>, failure: WorkspaceIssue) -> AnyElement {
    let retry = shell.clone();
    let choose = shell.clone();
    let path = display_path(&failure.path);
    let title = if failure.recovered {
        crate::i18n::text("shell.workspaceFolderUnavailable")
    } else {
        failure.reason
    };
    let retry_label = if failure.recovered {
        crate::i18n::text("shell.retryReading")
    } else {
        crate::i18n::text("common.retry")
    };
    let close_label = if failure.recovered {
        crate::i18n::text("framecontext.closeWorkspace")
    } else {
        crate::i18n::text("shell.dismiss")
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
                    .child(text(crate::i18n::text("shell.chooseAnotherFolder")))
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

fn folder(s: Rc<Shell>, bookshelf: bool) -> AnyElement {
    if let Some(failure) = s.failed_root.get() {
        return failed_workspace(s, failure);
    }
    let Some(root) = s.root.get() else {
        let open = s.clone();
        let empty = view()
            .rounded(px(9.0))
            .app_class("border-dashed")
            .border(border_width)
            .border_color(divider)
            .bg(|| color("paper").opacity(0.62))
            .p(px(10.0))
            .gap(px(7.0))
            .child(
                text(crate::i18n::text("shell.noFolderOpen"))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(font_size("label"))),
            )
            .child(
                text(crate::i18n::text("shell.openAWorkspaceToViewFiles"))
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
                    .child(text(crate::i18n::text("workspacemenu.openFolder")))
                    .on_press(move |_: &()| open.run("texzi.folder.open")),
            );
        return empty.into_element();
    };
    let mut expanded = s.expanded.get();
    folder_motion::retain_closing(&s, &mut expanded);
    let mut rows = vec![];
    let mut errors = vec![];
    let Some(policy) = s.settings.folder_rules(&root).compile() else {
        return text(crate::i18n::text("folders.invalid")).into_element();
    };
    let mut remaining = policy.limits.max_files;
    let mut reads = 0;
    let started = std::time::Instant::now();
    tree_rows(
        &root,
        &policy,
        &mut remaining,
        &mut reads,
        &root,
        &expanded,
        0,
        &mut rows,
        &mut errors,
    );
    log::debug!(
        "workspace enumeration reason=visible-tree root=workspace elapsed_ms={} entries={} visible={}",
        started.elapsed().as_millis(),
        reads,
        rows.len()
    );
    scroll()
        .flex_1()
        .child(
            view()
                .child(file_actions::root_row(s.clone(), root.clone(), bookshelf))
                .child((!errors.is_empty()).then(|| text(errors.join("\n"))))
                .children(folder_motion::rows(&s, &rows, bookshelf, &|row| {
                    let TreeEntry {
                        path,
                        depth,
                        directory,
                        size,
                    } = row;
                    let label = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let opened = folder_motion::progress(&s, &path);
                    let disclosure = opened.clone();
                    let kind = (!directory).then(|| file_kind(&path)).flatten();
                    let s = s.clone();
                    let dirty_shell = s.clone();
                    let dirty_path = path.clone();
                    let dirty = computed(move || {
                        !directory
                            && save_status::opened_document(&dirty_shell, &dirty_path)
                                .is_some_and(|doc| save_status::is_dirty(&doc))
                    });
                    let opened_in_desk = computed({
                        let shell = s.clone();
                        let path = path.clone();
                        move || {
                            bookshelf
                                && !directory
                                && save_status::opened_document(&shell, &path).is_some()
                        }
                    });
                    let accessible_name = label.clone();
                    let highlighted = s.clone();
                    let drop_shell = s.clone();
                    let drop_path = path.clone();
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
                    let button = nsh_base::button()
                        .w_full()
                        .h(px(if bookshelf {
                            bookshelf::TREE_HEIGHT
                        } else {
                            28.0
                        }))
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
                                crate::i18n::format(
                                    "shell.accessDirty",
                                    &[("accessible_name", &accessible_name)],
                                )
                            } else if opened_in_desk.get() {
                                crate::i18n::format(
                                    "shell.onDesk",
                                    &[("accessible_name", &accessible_name)],
                                )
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
                            crate::origami_icons::glyph("chevron-right", 12.0).rotate(move || {
                                nsh_core::geometry::radians(
                                    disclosure() * std::f32::consts::FRAC_PI_2,
                                )
                            })
                        }))
                        .child(directory.then(|| crate::origami_icons::folder_disclosure(opened)))
                        .child(
                            kind.and_then(|kind| kind.tree_icon)
                                .map(|icon| crate::origami_icons::glyph(icon, 15.0)),
                        )
                        .child((!bookshelf).then(|| kind.map(file_type_chip)).flatten())
                        .child(if bookshelf {
                            bookshelf::tree_title(label, selected).into_element()
                        } else {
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
                                .text_overflow(EllipsizeMode::Tail)
                                .into_element()
                        })
                        .child(size.filter(|&bytes| bytes >= LARGE_BYTES).map(|bytes| {
                            let mib = bytes as f64 / (1024.0 * 1024.0);
                            large_file_chip(if mib >= 1024.0 {
                                format!("{:.1} GiB", mib / 1024.0)
                            } else {
                                format!("{mib:.0} MiB")
                            })
                        }))
                        .child(when(
                            move || {
                                if bookshelf {
                                    opened_in_desk.get()
                                } else {
                                    dirty.get()
                                }
                            },
                            move || {
                                view()
                                    .size(px(6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(move || {
                                        color(if bookshelf { "iris" } else { "warning-fg" })
                                    })
                            },
                        ))
                        .on_press(move |_: &()| {
                            if directory {
                                folder_motion::toggle(&s, &path);
                            } else {
                                s.open(&path);
                            }
                        });
                    if directory {
                        let content = file_actions::directory(
                            drop_shell.clone(),
                            root.clone(),
                            drop_path.clone(),
                            bookshelf_new_file::directory_row(
                                drop_shell.clone(),
                                root.clone(),
                                drop_path.clone(),
                                button,
                            ),
                        );
                        workspace_motion::drop_zone(
                            drop_shell,
                            workspace_motion::DropTarget::Directory(drop_path),
                            content,
                        )
                        .into_element()
                    } else {
                        button.into_element()
                    }
                })),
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
        .filter(|id| *id != COPY_MARKDOWN && shell.routes_rich_command(id))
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
                    crate::i18n::text("shell.commandUnavailable").to_owned()
                } else if spotlight {
                    crate::i18n::format("shell.commandGroup", &[("group", &command.group)])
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
    Files,
    History,
    Commands,
}

impl QuickScope {
    fn page(self, backward: bool) -> Self {
        let pages = [Self::All, Self::Files, Self::History, Self::Commands];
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
                    crate::i18n::text("notifications.hideDetails")
                } else {
                    crate::i18n::text("shell.details")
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
    open_source_hit(shell, hit, root, false);
}
fn open_source_hit(shell: &Rc<Shell>, hit: &SearchHit, root: PathBuf, frozen: bool) {
    let original = shell.results.active.get_untracked();
    let opened = || -> Result<_, String> {
        let doc = if let Some((id, revision)) = hit.stamp.as_ref().and_then(|s| s.draft) {
            let changed = crate::i18n::text("shell.contentChangedSearchAgain");
            let doc = shell
                .docs
                .with_untracked(|ds| ds.iter().find(|d| d.id == id).cloned())
                .ok_or(changed)?;
            if doc.source.search_snapshot()?.0.revision.0 != revision
                || !shell.focus_open_document(id)
            {
                return Err(changed.into());
            }
            shell.current().filter(|d| d.id == id).unwrap_or(doc)
        } else {
            let path = hit.path.canonicalize().map_err(|e| e.to_string())?;
            if !path.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
                return Err(
                    crate::i18n::text("shell.fileMovedOutsideTheWorkspaceSearchAgain").into(),
                );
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
                shell.open_with_encoding_hint(
                    path,
                    None,
                    false,
                    hit.stamp
                        .as_ref()
                        .filter(|v| v.gbk)
                        .map(|_| texzi_document::files::Encoding::GbkWebEncodingRs0844),
                )?
            };
            doc
        };
        if !doc.editable_body_ready() {
            return Err(crate::i18n::text("shell.fileNowOpensAsReadCurrentStatus").into());
        }
        let (snapshot, _) = doc.source.search_snapshot()?;
        let range = hit
            .verified_range(&snapshot.body)
            .ok_or(crate::i18n::text("shell.contentChangedSearchAgain"))?;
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
        if !frozen {
            shell
                .sidebar_selected
                .set(Some((hit.path.clone(), hit.source_match.clone())));
        }
        Ok(doc)
    };
    let doc = match opened() {
        Ok(doc) => doc,
        Err(error) => {
            if frozen {
                shell.results.active.set(original);
                shell.notice.set(error);
                return;
            }
            shell
                .search_notice
                .set(crate::i18n::format("shell.locateFailed", &[("error", &error)]).into());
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
        "" | "folder"
            | compare_docs::PANEL
            | goto_line::PANEL
            | templates::PANEL
            | text_transform_panel::PANEL
            | language_picker::PANEL
    ) || is_quick_panel(&mode)
        || find_panel::is_open(&mode)
    {
        return None;
    }
    if mode == line_endings::PANEL {
        return Some(line_endings::panel(s));
    }
    let close = s.clone();
    let mut panel = view().p(px(8.0)).gap(px(8.0)).bg(frame).child(
        center_action(nsh_base::button())
            .child(text(crate::i18n::text("shell.closePanelEsc")))
            .on_press(move |_: &()| close.close_panel()),
    );
    if mode == "groups" {
        let first = s.clone();
        let second = s.clone();
        let exists = s.split.get().is_some();
        panel = panel
            .child(
                center_action(nsh_base::button())
                    .child(text(crate::i18n::text("shell.editorGroup1")))
                    .on_press(move |_: &()| {
                        first.focus_group(1);
                        first.panel.set(String::new());
                    }),
            )
            .child(
                center_action(nsh_base::button())
                    .child(text(if exists {
                        crate::i18n::text("shell.editorGroup2")
                    } else {
                        crate::i18n::text("shell.editorGroup2Missing")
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

    thread_local! {
        static EDITOR_CLEANUP_CHECKED: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn EditorCleanupFixture() -> impl IntoElement {
        let (document, (laid_out, focus)) =
            nsh_core::element::create_root(|| (signal(true), signal(Some(false))));
        source_editor_unmounted(laid_out, focus);
        assert!(!laid_out.get());
        assert_eq!(focus.get(), None);

        focus.set(Some(true));
        source_editor_unmounted(laid_out, focus);
        assert_eq!(focus.get(), Some(true));

        let (editor_view, ()) = nsh_core::element::create_root(|| {
            cleanup(move || {
                source_editor_unmounted(laid_out, focus);
                clear_editor_focus(focus, true);
                EDITOR_CLEANUP_CHECKED.set(true);
            })
        });
        document.dispose();
        assert!(laid_out.try_get().is_none());
        assert!(focus.try_get().is_none());
        editor_view.dispose();
        view()
    }

    #[test]
    fn editor_cleanup_tolerates_a_disposed_document_owner() {
        EDITOR_CLEANUP_CHECKED.set(false);
        let mut core =
            nsh_core::Core::new(nsh_core::ApproxTextEngine, Size::new(px(335.0), px(240.0)));
        core.mount_root(&nsh_core::element::Root::new::<EditorCleanupFixture>(|| ()));
        for _ in 0..4 {
            core.run_component_tasks();
            let _ = core.commit();
        }
        assert!(EDITOR_CLEANUP_CHECKED.get());
    }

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
        assert!(status.counts.contains("1 个文件"));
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
