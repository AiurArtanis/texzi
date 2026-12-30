use crate::origami::PaletteId;
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub(crate) mod portable;

pub const ICON_EDITION: &str = "appearance.iconEdition";
pub const UI_LANGUAGE: &str = "appearance.uiLanguage";
pub const THEME: &str = "appearance.theme";
pub const PALETTE: &str = "appearance.palette";
pub const UI_ZOOM: &str = "appearance.uiZoom";
pub const UI_FONT: &str = "appearance.uiFont";
pub const BODY_FONT: &str = "editor.proseFont";
pub const FONT_FAMILY: &str = "editor.monoFont";
pub const FONT_SIZE: &str = "editor.fontSize";
pub const LINE_NUMBERS: &str = "editor.lineNumbers";
// Existing global/folder input policy and per-document overrides remain independent.
pub const TAB_DISPLAY_WIDTH: &str = "editor.tabDisplayWidth";
pub const TAB_SIZE: &str = "editor.tabSize";
pub const WRAP_TEXT: &str = "editor.wordWrap.text";
pub const WRAP_MARKDOWN: &str = "editor.wordWrap.markdown";
pub const WRAP_CODE: &str = "editor.wordWrap.code";
pub const DEFAULT_ENCODING: &str = "files.defaultEncoding";
pub const DEFAULT_EOL: &str = "files.defaultEol";
pub const LIST_SPACING: &str = "markdown.richListSpacing";
pub const OUTLINE_RANGE: &str = "markdown.outlineRange";
pub const HEADING_NUMBERS: &str = "markdown.headingNumbers";
pub const FIT_TABLES: &str = "markdown.fitTables";
pub const ORDERED_STYLE: &str = "markdown.orderedListStyle";
pub const MARKDOWN_VIEW: &str = "markdown.defaultView";
pub const MERMAID_PREVIEW: &str = "markdown.mermaidPreview";
pub const MARKDOWN_AUTO_CJK_SPACING: &str = "markdown.autoCjkSpacing";
pub const MARKDOWN_COMMAND_TRIGGER: &str = "markdown.commandTrigger";
pub(crate) const DOT_OR_BACKTICK: &str = "dot-or-backtick";
pub const MARKDOWN_CONTENT_WIDTH: &str = "markdown.contentWidth";
pub const WORKBENCH_LAYOUT: &str = "workbench.layout";
pub(super) const BOOKSHELF_DESK_SHARE: &str = "workbench.bookshelfDeskShare";
pub const SPLIT_DIRECTION: &str = "workbench.splitDirection";
pub const TAB_CLOSE: &str = "workbench.tabCloseButton";
pub const AUTO_SAVE: &str = "files.autoSave";
pub const MINIMAP: &str = "editor.minimap";
pub const MINIMAP_STYLE: &str = "editor.minimapStyle";
pub const RESTORE: &str = "session.restoreOnStartup";
pub const DEFAULT_BLITZ_SHORTCUT: &str = "Ctrl+Win+B";
pub const BLITZ_SHORTCUT: &str = "blitz.globalShortcut";
pub const TASKBAR_HISTORY: &str = "workbench.taskbarHistory";
pub const UPDATE_CHECK_ON_STARTUP: &str = "updates.checkOnStartup";
pub const HUGE_FILE_THRESHOLD: &str = "performance.hugeFileThresholdMiB";
pub const PAGED_PREVIEW_LINES: &str = "performance.pagedPreviewLines";

pub const ENABLED: &[&str] = &[
    UI_LANGUAGE,
    THEME,
    PALETTE,
    ICON_EDITION,
    UI_ZOOM,
    FONT_SIZE,
    UI_FONT,
    BODY_FONT,
    FONT_FAMILY,
    WRAP_TEXT,
    WRAP_MARKDOWN,
    WRAP_CODE,
    LINE_NUMBERS,
    TAB_DISPLAY_WIDTH,
    DEFAULT_ENCODING,
    DEFAULT_EOL,
    MARKDOWN_VIEW,
    LIST_SPACING,
    OUTLINE_RANGE,
    HEADING_NUMBERS,
    FIT_TABLES,
    ORDERED_STYLE,
    MARKDOWN_AUTO_CJK_SPACING,
    MERMAID_PREVIEW,
    MARKDOWN_COMMAND_TRIGGER,
    MARKDOWN_CONTENT_WIDTH,
    WORKBENCH_LAYOUT,
    SPLIT_DIRECTION,
    TAB_CLOSE,
    AUTO_SAVE,
    MINIMAP,
    MINIMAP_STYLE,
    RESTORE,
    BLITZ_SHORTCUT,
    TASKBAR_HISTORY,
    UPDATE_CHECK_ON_STARTUP,
    HUGE_FILE_THRESHOLD,
    PAGED_PREVIEW_LINES,
];

pub fn definition(id: &str) -> &'static Value {
    static DESKTOP_FEATURES: OnceLock<Value> = OnceLock::new();
    if matches!(
        id,
        BLITZ_SHORTCUT
            | MERMAID_PREVIEW
            | TASKBAR_HISTORY
            | UPDATE_CHECK_ON_STARTUP
            | BOOKSHELF_DESK_SHARE
            | UI_FONT
            | BODY_FONT
            | FONT_FAMILY
    ) {
        let definitions = DESKTOP_FEATURES.get_or_init(|| {
            json!({
                UI_FONT: {
                    "id": UI_FONT, "category": "外观", "name": "UI 字体",
                    "description": "用于菜单、标签和设置。",
                    "type": "string", "default": "system", "scope": ["user"]
                },
                BODY_FONT: {
                    "id": BODY_FONT, "category": "Markdown", "name": "编辑器正文字体",
                    "description": "用于 Markdown 富文本正文、标题和普通文本文档。",
                    "type": "string", "default": "system", "scope": ["user"]
                },
                FONT_FAMILY: {
                    "id": FONT_FAMILY, "category": "编辑器", "name": "等宽代码字体",
                    "description": "用于代码文件、Markdown 源码、行内代码和代码块。",
                    "type": "string", "default": "Cascadia Mono, Consolas", "scope": ["user", "workspaceLocal"]
                },
                BOOKSHELF_DESK_SHARE: {
                    "id": BOOKSHELF_DESK_SHARE,
                    "name": "书架案头高度",
                    "type": "integer",
                    "min": 0,
                    "max": 1000,
                    "default": 380,
                    "scope": ["user"]
                },
                BLITZ_SHORTCUT: {
                    "id": BLITZ_SHORTCUT,
                    "category": "快捷键",
                    "name": "闪写全局快捷键",
                    "description": "默认 Ctrl+Win+B，仅支持清除。",
                    "type": "string",
                    "default": DEFAULT_BLITZ_SHORTCUT,
                    "apply": "立即生效",
                    "scope": ["user"]
                },
                MERMAID_PREVIEW: {
                    "id": MERMAID_PREVIEW, "category": "Markdown", "name": "Mermaid 图表预览",
                    "description": "在富文本中离线预览流程图、时序图、思维导图、类图、状态图、甘特图、饼图、旅程图和 C4 图。保留安全的 classDef 纯色和线型，低对比度时自动调整，系统高对比度下使用系统配色。关闭后只显示源码。",
                    "type": "boolean", "options": [{"label":"on","value":true},{"label":"off","value":false}],
                    "default": true, "apply":"立即生效", "scope":["user"]
                },
                TASKBAR_HISTORY: {
                    "id": TASKBAR_HISTORY,
                    "category": "窗口与标签",
                    "name": "任务栏最近资料",
                    "description": "允许 Windows 在 Texzi 的跳转列表中记录和展示新打开的本地文件与文件夹。关闭会清除本入口的历史，固定项由你管理。",
                    "type": "boolean",
                    "options": [{"label": "on", "value": true},{"label": "off", "value": false}],
                    "default": false,
                    "apply": "立即生效",
                    "scope": ["user"]
                },
                UPDATE_CHECK_ON_STARTUP: {
                    "id": UPDATE_CHECK_ON_STARTUP,
                    "category": "关于与更新",
                    "name": "启动时检查更新",
                    "description": "安装版在启用签名更新时自动下载，便携版只提醒。关闭后停止后台检查和下载。",
                    "type": "boolean",
                    "options": [
                        {"label": "on", "value": true},
                        {"label": "off", "value": false}
                    ],
                    "default": true,
                    "apply": "立即生效",
                    "scope": ["user"]
                },
            })
        });
        return &definitions[id];
    }
    if matches!(
        id,
        LIST_SPACING | ORDERED_STYLE | HEADING_NUMBERS | FIT_TABLES | OUTLINE_RANGE
    ) {
        static LISTS: OnceLock<Value> = OnceLock::new();
        return &LISTS.get_or_init(||json!({
            OUTLINE_RANGE:{"id":OUTLINE_RANGE,"category":"Markdown","type":"range","name":"大纲层级","description":"限定大纲可显示的标题范围。默认显示 H1–H5，最深到 H6。","scope":["user"],"default":[1,5]},
            HEADING_NUMBERS:{"id":HEADING_NUMBERS,"category":"Markdown","type":"boolean","name":"标题编号","description":"按标题树在富文本和大纲中显示编号，不写入原文。","scope":["user"],"default":false,"options":[{"value":false,"label":"off"},{"value":true,"label":"on"}]},
            FIT_TABLES:{"id":FIT_TABLES,"category":"Markdown","type":"boolean","name":"宽表优先折行","description":"在正文宽度内分配列宽，放不下时仅表格可横滚。关闭后按内容分配列宽。","scope":["user"],"default":true,"options":[{"value":false,"label":"off"},{"value":true,"label":"on"}]},
            LIST_SPACING:{"id":LIST_SPACING,"category":"Markdown","type":"enum","name":"富文本间距","description":"调整段落、列表项和列表续行间距，不增删原文空行。","scope":["user"],"default":"moderate","apply":"立即生效","options":[{"value":"moderate","label":"适中（默认）"},{"value":"compact","label":"紧凑"},{"value":"loose","label":"松散"}]},
            ORDERED_STYLE:{"id":ORDERED_STYLE,"category":"Markdown","type":"enum","name":"有序列表编号样式","description":"仅改变富文本显示，不改写 Markdown 源码（复制带 Markdown 标记、撤销与导出照常）。","scope":["user"],"default":"cycle","apply":"立即生效","options":[{"value":"cycle","label":"按深度轮换（默认）"},{"value":"path","label":"层级路径"},{"value":"numeric","label":"各级数字"}]}
        }))[id];
    }
    if id == MINIMAP_STYLE {
        static STYLE: OnceLock<Value> = OnceLock::new();
        return STYLE.get_or_init(|| json!({
            "id": MINIMAP_STYLE, "category": "编辑器", "type": "enum",
            "name": "代码缩略图", "description": "在代码文件中显示行轮廓或代码块。关闭后不占用空间，不影响 Markdown 大纲。",
            "options": [
                {"value":"off","label":"关闭"},
                {"value":"lines","label":"线条"},
                {"value":"blocks","label":"代码块"}
            ], "default":"lines", "scope":["user","workspaceLocal"]
        }));
    }
    if id == UI_ZOOM {
        static LEVELS: OnceLock<Value> = OnceLock::new();
        return LEVELS.get_or_init(|| {
            let options = [100, 115, 130, 145, 160, 175, 190, 205]
                .map(|n| json!({"value":n, "label":format!("{n}%")}));
            json!({
                "id": UI_ZOOM, "category": "编辑器", "name": "UI 缩放",
                "description": "按当前屏幕的系统比例缩放工作台控件和文字，不调整正文或代码字号。",
                "type":"enum", "options":options, "default":100, "scope":["user"]
            })
        });
    }
    if id == TAB_DISPLAY_WIDTH {
        static STOPS: OnceLock<Value> = OnceLock::new();
        return STOPS.get_or_init(|| {
            let options = [1, 2, 4].map(|width| json!({"value":width, "label":width.to_string()}));
            json!({
                "id": TAB_DISPLAY_WIDTH, "category": "编辑器",
                "name": "Tab 显示宽度",
                "description": "按 1、2 或 4 列显示制表符。不会修改文本或调整输入缩进。",
                "type": "enum",
                "options": options,
                "default": 2,
                "scope": ["user","workspaceLocal"]
            })
        });
    }
    if id == ICON_EDITION {
        static ICON_DEFINITION: OnceLock<Value> = OnceLock::new();
        return ICON_DEFINITION.get_or_init(|| {
            json!({
                "id": ICON_EDITION,
                "category": "外观",
                "name": "图标样式",
                "description": "灵动版中尚未适配的图标使用线稿版。高对比度下始终使用纯线性图标。",
                "type": "enum",
                "options": [
                    {"value": "fluid", "label": "灵动版"},
                    {"value": "line", "label": "线稿版"},
                    {"value": "outline", "label": "纯线性"}
                ],
                "default": "fluid",
                "scope": ["user"]
            })
        });
    }
    if id == UI_LANGUAGE {
        static LANGUAGE_DEFINITION: OnceLock<Value> = OnceLock::new();
        return LANGUAGE_DEFINITION.get_or_init(|| {
            json!({
                "id": UI_LANGUAGE,
                "category": "常用",
                "name": "界面语言",
                "description": "立即更改 Texzi 的界面语言。不会改变文档语言或语法高亮。",
                "type": "enum",
                "options": [
                    {"value": "zh-CN", "label": "简体中文"},
                    {"value": "en", "label": "English"}
                ],
                "default": "zh-CN",
                "scope": ["user"]
            })
        });
    }
    if id == PALETTE {
        static PALETTE_DEFINITION: OnceLock<Value> = OnceLock::new();
        return PALETTE_DEFINITION.get_or_init(|| {
            let options = PaletteId::ALL.map(|id| json!({"value": id.key(), "label": id.label()}));
            json!({
                "id": PALETTE,
                "category": "外观",
                "name": "主题配色",
                "description": "为浅色和深色外观选择一套配色。",
                "type": "enum",
                "options": options,
                "default": PaletteId::default().key(),
                "apply": "立即生效",
                "scope": ["user"]
            })
        });
    }
    // Product limits may be stricter than the suggested values in the original design.
    static PAGING: OnceLock<Value> = OnceLock::new();
    if matches!(id, HUGE_FILE_THRESHOLD | PAGED_PREVIEW_LINES) {
        let specs = PAGING.get_or_init(|| {
            serde_json::from_str(include_str!("paging-settings.json")).expect("paging settings")
        });
        return &specs[id];
    }
    static DEFINITIONS: OnceLock<Value> = OnceLock::new();
    let registry = DEFINITIONS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../docs/design-v1/data/settings.json"))
            .expect("bundled settings registry")
    });
    registry["settings"]
        .as_array()
        .expect("settings list")
        .iter()
        .find(|setting| setting["id"] == id)
        .expect("implemented setting is in the registry")
}

pub fn folder_supported(id: &str) -> bool {
    definition(id)["scope"]
        .as_array()
        .is_some_and(|scopes| scopes.iter().any(|scope| scope == "workspaceLocal"))
}

pub(super) fn outline_range(value: &Value) -> Option<(u8, u8)> {
    let [lo, hi] = value.as_array()?.as_slice() else {
        return None;
    };
    let (lo, hi) = (lo.as_u64()?, hi.as_u64()?);
    (1 <= lo && lo <= hi && hi <= 6).then_some((lo as u8, hi as u8))
}

// Versions before 0.8 stored H7 as the last level. Read those ranges up to H6
// and leave the file alone until this setting is next changed.
fn legacy_outline_range(id: &str, value: &Value) -> Option<Value> {
    let [lo, hi] = value.as_array()?.as_slice() else {
        return None;
    };
    let (lo, hi) = (lo.as_u64()?, hi.as_u64()?);
    (id == OUTLINE_RANGE && 1 <= lo && lo <= hi && hi == 7).then(|| json!([lo.min(6), 6]))
}

fn validate(id: &str, value: &Value) -> bool {
    if id == BLITZ_SHORTCUT {
        return value.as_str().is_some_and(|shortcut| {
            let shortcut = shortcut.trim();
            shortcut.is_empty()
                || shortcut.contains('+')
                    && nsh_core::keymap::Keystroke::parse(shortcut, nsh_core::platform::Os::Windows)
                        .is_ok()
        });
    }
    let spec = definition(id);
    match spec["type"].as_str() {
        Some("integer") => value.as_i64().is_some_and(|n| {
            n >= spec["min"].as_i64().unwrap() && n <= spec["max"].as_i64().unwrap()
        }),
        Some("range") => id == OUTLINE_RANGE && outline_range(value).is_some(),
        Some("boolean") => value.is_boolean(),
        Some("string") => value.as_str().is_some_and(|value| {
            value
                .split(',')
                .all(|family| !family.trim().is_empty() && !family.chars().any(char::is_control))
        }),
        Some("enum") => spec["options"]
            .as_array()
            .is_some_and(|options| options.iter().any(|option| &option["value"] == value)),
        _ => false,
    }
}

pub fn new_document_format(
    encoding: &str,
    eol: &str,
) -> (texzi_document::files::Format, texzi_document::Eol) {
    use texzi_document::{
        Eol,
        files::{Encoding, Format},
    };
    let (encoding, bom) = match encoding {
        "utf-8-bom" => (Encoding::Utf8, true),
        "utf-16le" => (Encoding::Utf16Le, true),
        "utf-16be" => (Encoding::Utf16Be, true),
        "gbk" => (Encoding::GbkWebEncodingRs0844, false),
        "gb18030" => (Encoding::Gb18030WebEncodingRs0844, false),
        "windows-1252" => (Encoding::Windows1252, false),
        _ => (Encoding::Utf8, false),
    };
    let eol = if eol == "LF" { Eol::Lf } else { Eol::CrLf };
    (Format { encoding, bom }, eol)
}

pub fn body_font_stack(value: &str) -> String {
    if value.eq_ignore_ascii_case("system") {
        "system-ui".into()
    } else {
        format!("{value}, Microsoft YaHei UI, system-ui")
    }
}

pub fn source_font_stack(value: &str) -> String {
    if value.eq_ignore_ascii_case("system") {
        "system-ui".into()
    } else {
        format!("{value}, Consolas, system-ui")
    }
}

fn empty() -> Value {
    json!({"version": 1, "user": {}, "folders": {}})
}

fn read(path: &Path) -> io::Result<Value> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty()),
        Err(error) => return Err(error),
    };
    let data: Value = serde_json::from_slice(&bytes)?;
    if !data.is_object()
        || ["user", "folders"]
            .iter()
            .any(|key| data.get(key).is_some_and(|entry| !entry.is_object()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "设置文件结构无效",
        ));
    }
    Ok(data)
}

fn folder_key(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    match path.to_str() {
        Some(text) => text.to_owned(),
        None => path
            .as_os_str()
            .encode_wide()
            .fold(String::from("utf16:"), |mut key, unit| {
                use std::fmt::Write as _;
                write!(key, "{unit:04x}").unwrap();
                key
            }),
    }
}

// Keep the original scope of a pre-0.6.4 font until edited or reset.
fn legacy_font(id: &str) -> Option<&'static str> {
    match id {
        BODY_FONT => Some("markdown.bodyFont"),
        FONT_FAMILY => Some("editor.fontFamily"),
        _ => None,
    }
}

fn scoped_value(scope: &Value, id: &str) -> Option<Value> {
    let value = scope.get(id).or_else(|| scope.get(legacy_font(id)?))?;
    stored_value(id, value)
}

fn effective(data: &Value, id: &str, root: Option<&Path>) -> (Value, &'static str) {
    if folder_supported(id)
        && let Some(root) = root
    {
        if let Some(value) = scoped_value(&data["folders"][folder_key(root)], id) {
            return (value, "当前文件夹");
        }
    }
    if let Some(value) = scoped_value(&data["user"], id) {
        return (value, "用户");
    }
    // Preserve an explicit opt-out in pre-style preferences, but not the
    // old default of hiding both accessories on a fresh installation.
    if id == MINIMAP_STYLE {
        let (side, origin) = effective(data, MINIMAP, root);
        if side == "off" && origin != "默认" {
            return (side, origin);
        }
    }
    (definition(id)["default"].clone(), "默认")
}

fn legacy_blitz_default(value: &Value) -> bool {
    use nsh_core::desktop::Shortcut;
    value.as_str().is_some_and(|key| {
        Shortcut::parse(key.trim(), false)
            .is_ok_and(|chord| Shortcut::parse("meta+b", false).is_ok_and(|old| old == chord))
    })
}

fn stored_value(id: &str, value: &Value) -> Option<Value> {
    if id == BLITZ_SHORTCUT && legacy_blitz_default(value) {
        return Some(json!(DEFAULT_BLITZ_SHORTCUT));
    }
    if id == MINIMAP
        && let Some(enabled) = value.as_bool()
    {
        return Some(json!(if enabled { "right" } else { "off" }));
    }
    if id == MARKDOWN_COMMAND_TRIGGER && legacy_command_trigger(value) {
        return Some(json!(DOT_OR_BACKTICK));
    }
    if let Some(range) = legacy_outline_range(id, value) {
        return Some(range);
    }
    (!value.is_null() && validate(id, value)).then(|| value.clone())
}

fn legacy_command_trigger(value: &Value) -> bool {
    matches!(value.as_str(), Some("middle-dot" | "backtick"))
}

fn change(data: &mut Value, id: &str, root: Option<&Path>, value: Option<Value>) -> io::Result<()> {
    if id == TASKBAR_HISTORY && root.is_none() && value != Some(Value::Bool(true)) {
        // Commit the opt-out and its cleanup intent in the same settings write.
        // A quick re-enable must not forget a failed or interrupted STA job.
        let next = data["taskbarReset"]["epoch"]
            .as_u64()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        data["taskbarReset"] = json!({"epoch":next,"done":{}});
    }
    let scope = match root {
        Some(root) => &mut data["folders"][folder_key(root)],
        None => &mut data["user"],
    };
    if let Some(old) = legacy_font(id)
        && let Some(object) = scope.as_object_mut()
    {
        object.remove(old);
    }
    if let Some(value) = value {
        if scope.is_null() {
            *scope = json!({});
        }
        let object = scope
            .as_object_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "该范围的设置结构无效"))?;
        object.insert(id.into(), value);
    } else if let Some(object) = scope.as_object_mut() {
        object.remove(id);
    }
    Ok(())
}

pub(crate) struct TaskbarReset {
    path: PathBuf,
    pub(crate) epoch: u64,
}

impl TaskbarReset {
    fn pending(data: &Value, id: &str, path: &Path) -> Option<Self> {
        let reset = data.get("taskbarReset")?;
        if reset["done"][id] == true {
            return None;
        }
        Some(Self {
            path: path.to_owned(),
            epoch: reset["epoch"].as_u64()?,
        })
    }

    // The STA acknowledges a completed AppID-scoped clear only. A later
    // opt-out, a failed lock or a missing settings file never becomes a proof.
    pub(crate) fn complete(&self, id: &str) -> io::Result<()> {
        write_locked(&self.path, false, |data| {
            let reset = &mut data["taskbarReset"];
            if reset["epoch"].as_u64() != Some(self.epoch) {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            reset["done"]
                .as_object_mut()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?
                .insert(id.to_owned(), Value::Bool(true));
            Ok(())
        })
        .map(|_| ())
    }
}

impl Settings {
    pub(crate) fn taskbar_reset(&self, id: &str) -> Option<TaskbarReset> {
        self.data
            .with(|data| TaskbarReset::pending(data, id, self.path.as_deref()?))
    }
}

fn write(path: &Path, edit: impl FnOnce(&mut Value) -> io::Result<()>) -> io::Result<Value> {
    write_locked(path, true, edit)
}

fn write_locked(
    path: &Path,
    migrate_legacy: bool,
    edit: impl FnOnce(&mut Value) -> io::Result<()>,
) -> io::Result<Value> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = path.parent().expect("settings path has a parent");
    fs::create_dir_all(directory)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("settings.lock"))?;
    if migrate_legacy {
        lock.lock()?;
    } else {
        lock.try_lock().map_err(io::Error::from)?;
    }
    let mut data = read(path)?;
    if migrate_legacy && legacy_blitz_default(&data["user"][BLITZ_SHORTCUT]) {
        change(
            &mut data,
            BLITZ_SHORTCUT,
            None,
            Some(json!(DEFAULT_BLITZ_SHORTCUT)),
        )?;
    }
    if migrate_legacy && legacy_command_trigger(&data["user"][MARKDOWN_COMMAND_TRIGGER]) {
        change(
            &mut data,
            MARKDOWN_COMMAND_TRIGGER,
            None,
            Some(json!(DOT_OR_BACKTICK)),
        )?;
    }
    edit(&mut data)?;
    let temporary = directory.join(format!(
        "settings-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let write_result = (|| {
        serde_json::to_writer_pretty(&mut file, &data)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_opt_out_survives_rapid_reenable_restart_and_late_completion() {
        let root = std::env::temp_dir().join(format!("texzi-history-reset-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let toggle = |enabled| {
            write(&path, |data| {
                change(data, TASKBAR_HISTORY, None, Some(json!(enabled)))
            })
            .unwrap()
        };
        let pending = |id: &str| TaskbarReset::pending(&read(&path).unwrap(), id, &path);
        toggle(false);
        let old = pending("app1").unwrap();
        toggle(true);
        assert!(pending("app1").is_some());
        toggle(false);
        toggle(true);
        assert!(old.complete("app1").is_err());
        pending("app1").unwrap().complete("app1").unwrap();
        assert!(pending("app1").is_none() && pending("app2").is_some());
        assert_eq!(read(&path).unwrap()["user"][TASKBAR_HISTORY], true);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn blitz_migrates_the_old_chord_and_keeps_a_cleared_binding_after_restart() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root =
            std::env::temp_dir().join(format!("texzi-blitz-migration-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        assert_eq!(effective(&empty(), BLITZ_SHORTCUT, None).0, "Ctrl+Win+B");
        for (old, expected) in [
            ("Win+B", "Ctrl+Win+B"),
            ("meta+b", "Ctrl+Win+B"),
            ("Ctrl+Alt+F9", "Ctrl+Alt+F9"),
            ("", ""),
        ] {
            let mut data = empty();
            data["user"][BLITZ_SHORTCUT] = json!(old);
            fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
            let settings = Settings::update_fixture(path.clone());
            assert_eq!(settings.effective(BLITZ_SHORTCUT, None).0, expected);
            assert!(settings.apply(FONT_SIZE, None, Some(json!(17))));
            assert_eq!(read(&path).unwrap()["user"][BLITZ_SHORTCUT], expected);
            assert!(settings.apply(BLITZ_SHORTCUT, None, Some(json!(""))));
            let reopened = Settings::update_fixture(path.clone());
            assert_eq!(reopened.effective(BLITZ_SHORTCUT, None).0, "");
            assert_eq!(reopened.effective(FONT_SIZE, None).0, 17);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ui_zoom_and_code_map_reopen_independently_of_font_and_outline() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-ui-zoom-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let prefs = Settings::update_fixture(path.clone());
        assert_eq!(prefs.effective(UI_ZOOM, None).0, 100);
        assert!(!validate(UI_ZOOM, &json!(125)));
        assert!(!folder_supported(UI_ZOOM));
        for (key, value) in [
            (FONT_SIZE, json!(17)),
            (MINIMAP, json!("off")),
            (UI_ZOOM, json!(205)),
            (MINIMAP_STYLE, json!("blocks")),
        ] {
            assert!(prefs.apply(key, None, Some(value.clone())));
        }
        let opened = Settings::update_fixture(path.clone());
        assert_eq!(opened.effective(UI_ZOOM, None).0, 205);
        assert_eq!(opened.effective(FONT_SIZE, None).0, 17);
        assert_eq!(opened.effective(MINIMAP_STYLE, None).0, "blocks");
        assert_eq!(opened.effective(MINIMAP, None).0, "off");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_fonts_keep_scope_until_replaced_or_reset() {
        let root = Path::new("font-workspace");
        let mut data = json!({
            "user": {"markdown.bodyFont":"Georgia","editor.fontFamily":"Consolas"},
            "folders": {(folder_key(root)): {"editor.fontFamily":"Cascadia Mono"}}
        });
        assert_eq!(effective(&data, BODY_FONT, Some(root)).0, "Georgia");
        assert_eq!(effective(&data, FONT_FAMILY, Some(root)).0, "Cascadia Mono");
        change(&mut data, BODY_FONT, None, Some(json!("Cambria"))).unwrap();
        change(&mut data, FONT_FAMILY, Some(root), None).unwrap();
        assert_eq!(data["user"]["editor.proseFont"], "Cambria");
        assert!(data["user"].get("markdown.bodyFont").is_none());
        assert_eq!(effective(&data, FONT_FAMILY, Some(root)).0, "Consolas");
        change(&mut data, BODY_FONT, None, None).unwrap();
        assert_eq!(effective(&data, BODY_FONT, None).0, "system");
    }

    #[test]
    fn independent_font_choices_survive_reopening_and_code_scope_reset() {
        let mut data = empty();
        let root = Path::new("font-workspace");
        for (id, name) in [
            (UI_FONT, "Segoe UI"),
            (BODY_FONT, "Georgia"),
            (FONT_FAMILY, "Consolas"),
        ] {
            change(&mut data, id, None, Some(json!(name))).unwrap();
        }
        change(
            &mut data,
            FONT_FAMILY,
            Some(root),
            Some(json!("Cascadia Mono")),
        )
        .unwrap();
        let mut data: Value = serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
        assert_eq!(effective(&data, FONT_FAMILY, Some(root)).0, "Cascadia Mono");
        change(&mut data, FONT_FAMILY, Some(root), None).unwrap();
        assert_eq!(effective(&data, FONT_FAMILY, Some(root)).0, "Consolas");
        assert_eq!(effective(&data, UI_FONT, Some(root)).0, "Segoe UI");
        assert_eq!(effective(&data, BODY_FONT, Some(root)).0, "Georgia");
    }

    #[test]
    fn automatic_child_obeys_explicit_opt_out_and_keeps_malformed_settings_intact() {
        let path = std::env::temp_dir().join(format!(
            "texzi-auto-settings-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let original = b"{invalid";
        fs::write(&path, original).unwrap();
        assert!(restore_enabled_at(&path));
        assert_eq!(fs::read(&path).unwrap(), original);
        for enabled in [false, true] {
            let bytes = serde_json::to_vec(&json!({"user":{(RESTORE): enabled}})).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert_eq!(restore_enabled_at(&path), enabled);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_quiet_layout_falls_back_without_changing_existing_settings() {
        let legacy = json!({
            "version": 1,
            "user": {(WORKBENCH_LAYOUT): "quiet", (SPLIT_DIRECTION): "down"},
            "folders": {}
        });
        assert_eq!(
            effective(&legacy, WORKBENCH_LAYOUT, None),
            (json!("modern"), "默认")
        );
        assert_eq!(
            effective(&legacy, SPLIT_DIRECTION, None),
            (json!("down"), "用户")
        );
        assert_eq!(legacy["user"][WORKBENCH_LAYOUT], "quiet");
        for mode in ["modern", "bookshelf"] {
            let known = json!({"user": {(WORKBENCH_LAYOUT): mode}});
            assert_eq!(
                effective(&known, WORKBENCH_LAYOUT, None),
                (json!(mode), "用户")
            );
        }
    }

    #[test]
    fn code_minimap_style_is_independent_of_the_markdown_outline() {
        let mut data = empty();
        assert_eq!(effective(&data, MINIMAP_STYLE, None).0, "lines");
        change(&mut data, MINIMAP, None, Some(json!(false))).unwrap();
        assert_eq!(effective(&data, MINIMAP_STYLE, None).0, "off");
        change(&mut data, MINIMAP_STYLE, None, Some(json!("blocks"))).unwrap();
        let path = Path::new(r"D:\notes");
        change(&mut data, MINIMAP_STYLE, Some(path), Some(json!("lines"))).unwrap();
        assert_eq!(effective(&data, MINIMAP_STYLE, Some(path)).0, "lines");
        assert_eq!(effective(&data, MINIMAP_STYLE, None).0, "blocks");
        assert_eq!(effective(&data, MINIMAP, None).0, "off");
        assert!(!validate(MINIMAP_STYLE, &json!("right")));
    }

    #[test]
    fn editor_accessory_keeps_explicit_sides_and_upgrades_legacy_minimap_settings() {
        let root = Path::new(r"D:\笔记");
        assert_eq!(
            effective(&empty(), MINIMAP, Some(root)),
            (json!("off"), "默认")
        );
        for (stored, expected) in [
            (json!(false), "off"),
            (json!(true), "right"),
            (json!("off"), "off"),
            (json!("left"), "left"),
            (json!("right"), "right"),
        ] {
            let mut data = empty();
            change(&mut data, MINIMAP, None, Some(stored.clone())).unwrap();
            assert_eq!(
                effective(&data, MINIMAP, Some(root)),
                (json!(expected), "用户")
            );
            assert_eq!(data["user"][MINIMAP], stored);
            change(&mut data, MINIMAP, Some(root), Some(json!("left"))).unwrap();
            assert_eq!(
                effective(&data, MINIMAP, Some(root)),
                (json!("left"), "当前文件夹")
            );
            assert!(validate(MINIMAP, &json!("right")));
            assert!(!validate(MINIMAP, &json!(true)));
        }
    }

    #[test]
    fn workbench_palette_roundtrips_independently_of_legacy_appearance_mode() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-palette-prefs-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        for mode in ["system", "light", "dark"] {
            let legacy = json!({"version": 1, "user": {(THEME): mode, "future.pref": true}});
            fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
            let preferences = Settings::with_path(Some(path.clone()));
            assert_eq!(preferences.effective(THEME, None), (json!(mode), "用户"));
            assert_eq!(preferences.palette(), PaletteId::SoftRibbon);
            assert!(!preferences.apply(PALETTE, None, Some(json!("unknown"))));
            assert!(!preferences.apply(
                PALETTE,
                Some(Path::new(r"C:\work")),
                Some(json!("mist-white"))
            ));
            assert_eq!(read(&path).unwrap(), legacy);

            for id in PaletteId::ALL {
                assert!(preferences.apply(PALETTE, None, Some(json!(id.key()))));
                let reopened = Settings::with_path(Some(path.clone()));
                assert_eq!(reopened.palette(), id);
                assert_eq!(reopened.effective(THEME, None), (json!(mode), "用户"));
            }
            let alternate = if mode == "dark" { "light" } else { "dark" };
            assert!(preferences.apply(THEME, None, Some(json!(alternate))));
            let reopened = Settings::with_path(Some(path.clone()));
            assert_eq!(reopened.effective(THEME, None), (json!(alternate), "用户"));
            assert_eq!(reopened.palette(), PaletteId::MistWhite);
            assert!(preferences.apply(THEME, None, Some(json!(mode))));
            assert!(preferences.apply(PALETTE, None, None));
            assert_eq!(preferences.palette(), PaletteId::SoftRibbon);
            assert_eq!(read(&path).unwrap()["user"], legacy["user"]);
        }
        fs::remove_file(&path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn resets_both_workbench_appearance_keys_in_one_settings_write() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-appearance-reset-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let lock = directory.join("settings.lock");
        let mut previous = json!({
            "version": 1,
            "user": {(THEME): "dark", (PALETTE): "autumn-glow", (TAB_SIZE): 6},
            "folders": {"workspace": {(FONT_SIZE): 20}}
        });
        fs::write(&path, serde_json::to_vec(&previous).unwrap()).unwrap();
        let preferences = Settings::with_path(Some(path.clone()));
        fs::create_dir(&lock).unwrap();
        assert!(!preferences.reset_appearance());
        assert_eq!(preferences.effective(THEME, None).0, json!("dark"));
        assert_eq!(preferences.palette(), PaletteId::AutumnGlow);
        assert!(preferences.error.get().is_some());
        assert_eq!(read(&path).unwrap(), previous);
        fs::remove_dir(&lock).unwrap();

        assert!(preferences.reset_appearance());
        assert!(preferences.error.get().is_none());
        let reopened = Settings::with_path(Some(path.clone()));
        assert_eq!(reopened.effective(THEME, None), (json!("system"), "默认"));
        assert_eq!(reopened.palette(), PaletteId::SoftRibbon);
        previous["user"] = json!({(TAB_SIZE): 6});
        assert_eq!(read(&path).unwrap(), previous);
        fs::remove_file(&path).unwrap();
        fs::remove_file(&lock).unwrap();
        fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn tab_display_width_reopens_per_scope_without_changing_legacy_indentation() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-tab-display-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let mut legacy = empty();
        change(&mut legacy, TAB_SIZE, None, Some(json!(6))).unwrap();
        change(&mut legacy, TAB_SIZE, Some(&root), Some(json!(8))).unwrap();
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let open = || Settings::with_path(Some(path.clone()));
        let prefs = open();
        let key = TAB_DISPLAY_WIDTH;
        assert_eq!(prefs.effective(key, Some(&root)).0, 2);
        assert!(!prefs.apply(key, None, Some(json!(3))));
        assert!(!prefs.apply(key, None, Some(json!(8))));
        assert!(prefs.apply(key, None, Some(json!(1))));
        for width in [4, 2, 1, 4] {
            assert!(prefs.apply(key, Some(&root), Some(json!(width))));
            let reopened = open();
            assert_eq!(reopened.effective(key, Some(&root)).0, width);
            assert_eq!(reopened.effective(key, None).0, 1);
            assert_eq!(reopened.effective(TAB_SIZE, Some(&root)).0, 8);
            assert_eq!(reopened.effective(TAB_SIZE, None).0, 6);
        }
        assert!(prefs.apply(key, Some(&root), None));
        assert_eq!(open().effective(key, Some(&root)).0, 1);
        assert!(prefs.apply(key, None, None));
        assert_eq!(read(&path).unwrap(), legacy);
        fs::remove_file(&path).unwrap();
        fs::remove_file(root.join("settings.lock")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn effective_preferences_keep_valid_lower_scopes_and_their_defaults() {
        let root = Path::new(r"C:\work");
        let mut data = empty();
        change(&mut data, FONT_SIZE, None, Some(json!(18))).unwrap();
        change(&mut data, FONT_SIZE, Some(root), Some(json!(22))).unwrap();
        assert_eq!(
            effective(&data, FONT_SIZE, Some(root)),
            (json!(22), "当前文件夹")
        );
        change(&mut data, FONT_SIZE, Some(root), Some(json!(37))).unwrap();
        assert_eq!(effective(&data, FONT_SIZE, Some(root)), (json!(18), "用户"));
        assert_eq!(effective(&data, TAB_SIZE, Some(root)), (json!(4), "默认"));
        assert_eq!(effective(&data, WRAP_MARKDOWN, None).0, json!("on"));
    }

    #[test]
    fn a_stored_h7_outline_range_reads_as_h6_without_rewriting_the_file() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-outline-migration-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let mut template = empty();
        change(&mut template, FONT_SIZE, None, Some(json!(18))).unwrap();
        for (stored, read, origin) in [
            (json!([1, 5]), json!([1, 5]), "用户"),
            (json!([2, 7]), json!([2, 6]), "用户"),
            (json!([6, 7]), json!([6, 6]), "用户"),
            (json!([7, 7]), json!([6, 6]), "用户"),
            (json!([5, 2]), json!([1, 5]), "默认"),
            (json!([0, 7]), json!([1, 5]), "默认"),
            (json!([2, 8]), json!([1, 5]), "默认"),
            (json!([1.5, 7]), json!([1, 5]), "默认"),
            (json!(["2", "7"]), json!([1, 5]), "默认"),
        ] {
            let mut data = template.clone();
            change(&mut data, OUTLINE_RANGE, None, Some(stored.clone())).unwrap();
            let bytes = serde_json::to_vec(&data).unwrap();
            fs::write(&path, &bytes).unwrap();
            let prefs = Settings::with_path(Some(path.clone()));
            assert_eq!(prefs.effective(OUTLINE_RANGE, None), (read, origin));
            assert_eq!(prefs.effective(FONT_SIZE, None).0, json!(18));
            assert_eq!(fs::read(&path).unwrap(), bytes);
            // Another setting keeps the stored range as it was written.
            assert!(prefs.apply(FIT_TABLES, None, Some(json!(false))));
            let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["user"][OUTLINE_RANGE], stored);
            assert_eq!(saved["user"][FONT_SIZE], json!(18));
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn automatic_markdown_spacing_defaults_off_and_persists_as_a_user_preference() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = Path::new(r"C:\texzi-spacing-settings-workspace");
        let directory =
            std::env::temp_dir().join(format!("texzi-spacing-settings-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let prefs = Settings::with_path(Some(path.clone()));
        let id = MARKDOWN_AUTO_CJK_SPACING;
        assert_eq!(prefs.effective(id, Some(root)), (json!(false), "默认"));
        assert!(!prefs.apply(id, Some(root), Some(json!(true))));
        assert!(!path.exists());
        assert!(prefs.apply(id, None, Some(json!(true))));
        assert_eq!(
            Settings::with_path(Some(path.clone())).effective(id, Some(root)),
            (json!(true), "用户")
        );
        assert!(prefs.apply(id, None, None));
        assert_eq!(
            Settings::with_path(Some(path.clone())).effective(id, None),
            (json!(false), "默认")
        );
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn icon_edition_persists_and_rejects_folder_overrides_and_unknown_styles() {
        let dir = std::env::temp_dir().join(format!("texzi-icon-edition-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        let runtime = nsh_core::element::Runtime::default();
        let _guard = runtime.enter();
        let settings = Settings::with_path(Some(path.clone()));
        assert_eq!(settings.effective(ICON_EDITION, None).0, "fluid");
        for mode in ["outline", "line", "fluid"] {
            assert!(settings.apply(ICON_EDITION, None, Some(json!(mode))));
            assert!(!settings.apply(ICON_EDITION, Some(&dir), Some(json!("line"))));
            assert!(!settings.apply(ICON_EDITION, None, Some(json!("other"))));
            let opened = Settings::with_path(Some(path.clone()));
            assert_eq!(opened.effective(ICON_EDITION, Some(&dir)).0, mode);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ui_language_persists_across_instances_without_changing_document_settings() {
        let dir = std::env::temp_dir().join(format!("texzi-locale-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        let runtime = nsh_core::element::Runtime::default();
        let _guard = runtime.enter();
        let first = Settings::with_path(Some(path.clone()));
        assert_eq!(first.ui_language(), crate::i18n::Language::Chinese);
        assert!(first.apply(MARKDOWN_VIEW, None, Some(json!("source"))));
        assert!(first.apply(UI_LANGUAGE, None, Some(json!("en"))));
        assert_eq!(read(&path).unwrap()["user"]["appearance.uiLanguage"], "en");
        let reopened = Settings::with_path(Some(path.clone()));
        assert_eq!(reopened.ui_language(), crate::i18n::Language::English);
        assert!(!reopened.apply(UI_LANGUAGE, Some(&dir), Some(json!("zh-CN"))));
        assert!(!reopened.apply(UI_LANGUAGE, None, Some(json!("en-US"))));
        assert_eq!(reopened.ui_language(), crate::i18n::Language::English);
        assert!(reopened.apply(UI_LANGUAGE, None, Some(json!("zh-CN"))));
        first.refresh();
        assert_eq!(first.ui_language(), crate::i18n::Language::Chinese);
        assert_eq!(first.effective(MARKDOWN_VIEW, None).0, json!("source"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rich_editor_trigger_and_reading_width_reload_from_their_supported_scopes() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let folder = Path::new(r"C:\texzi-reading-settings-fixture");
        let directory =
            std::env::temp_dir().join(format!("texzi-reading-settings-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let prefs = Settings::with_path(Some(path.clone()));
        assert_eq!(
            prefs.effective(MARKDOWN_COMMAND_TRIGGER, None).0,
            json!("slash")
        );
        assert_eq!(prefs.effective(MARKDOWN_CONTENT_WIDTH, None).0, json!(720));
        assert!(!prefs.apply(
            MARKDOWN_COMMAND_TRIGGER,
            Some(folder),
            Some(json!(DOT_OR_BACKTICK))
        ));
        for (id, default, changed) in [
            (OUTLINE_RANGE, json!([1, 5]), json!([2, 4])),
            (FIT_TABLES, json!(true), json!(false)),
            (HEADING_NUMBERS, json!(false), json!(true)),
        ] {
            assert_eq!(prefs.effective(id, None).0, default);
            assert!(prefs.apply(id, None, Some(changed.clone())));
            assert_eq!(
                Settings::with_path(Some(path.clone()))
                    .effective(id, None)
                    .0,
                changed
            );
            assert!(!prefs.apply(id, Some(folder), Some(default)));
        }
        for bad in [
            json!([0, 2]),
            json!([2, 8]),
            json!([2, 7]),
            json!([7, 7]),
            json!([1.5, 4]),
            json!([4, 3]),
            json!([1, 2, 3]),
            json!(1),
            json!(["1", 3]),
        ] {
            assert!(!prefs.apply(OUTLINE_RANGE, None, Some(bad)));
        }
        assert!(prefs.apply(OUTLINE_RANGE, None, Some(json!([6, 6]))));
        assert!(prefs.apply(OUTLINE_RANGE, None, None));
        assert_eq!(prefs.effective(OUTLINE_RANGE, None).0, json!([1, 5]));
        for (id, default, changed) in [
            (LIST_SPACING, "moderate", "loose"),
            (ORDERED_STYLE, "cycle", "path"),
        ] {
            assert_eq!(prefs.effective(id, None).0, json!(default));
            assert!(prefs.apply(id, None, Some(json!(changed))));
            assert!(!prefs.apply(id, None, Some(json!("invalid"))));
            assert_eq!(
                Settings::with_path(Some(path.clone()))
                    .effective(id, None)
                    .0,
                json!(changed)
            );
        }
        assert!(prefs.apply(MARKDOWN_COMMAND_TRIGGER, None, Some(json!(DOT_OR_BACKTICK))));
        assert!(!prefs.apply(MARKDOWN_COMMAND_TRIGGER, None, Some(json!("other"))));
        assert!(prefs.apply(MARKDOWN_CONTENT_WIDTH, Some(folder), Some(json!(640))));
        let reopened = Settings::with_path(Some(path.clone()));
        assert_eq!(
            reopened.effective(MARKDOWN_COMMAND_TRIGGER, None),
            (json!(DOT_OR_BACKTICK), "用户")
        );
        assert_eq!(
            reopened.effective(MARKDOWN_CONTENT_WIDTH, Some(folder)),
            (json!(640), "当前文件夹")
        );
        assert_eq!(
            reopened.effective(MARKDOWN_CONTENT_WIDTH, None).0,
            json!(720)
        );
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn command_trigger_upgrades_both_legacy_values_without_losing_other_settings() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-trigger-upgrade-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let lock = directory.join("settings.lock");
        let id = MARKDOWN_COMMAND_TRIGGER;
        let expected = json!({
            "version": 1,
            "user": {(id): DOT_OR_BACKTICK, "future.setting": true},
            "folders": {"test-folder": {(MARKDOWN_CONTENT_WIDTH): 640}}
        });
        for legacy in ["middle-dot", "backtick"] {
            let mut data = expected.clone();
            data["user"][id] = json!(legacy);
            fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
            fs::create_dir(&lock).unwrap();
            let prefs = Settings::with_path(Some(path.clone()));
            assert_eq!(prefs.effective(id, None), (json!(DOT_OR_BACKTICK), "用户"));
            assert_eq!(read(&path).unwrap(), data);
            fs::remove_dir(&lock).unwrap();

            prefs.refresh();
            assert_eq!(
                read(&path).unwrap(),
                data,
                "refresh does not write settings"
            );
            let reopened = Settings::with_path(Some(path.clone()));
            assert_eq!(
                reopened.effective(id, None),
                (json!(DOT_OR_BACKTICK), "用户")
            );
            assert!(reopened.apply(FONT_SIZE, None, Some(json!(18))));
            let mut changed = expected.clone();
            changed["user"][FONT_SIZE] = json!(18);
            assert_eq!(read(&path).unwrap(), changed);
            assert!(reopened.apply(id, None, Some(json!("slash"))));
            assert_eq!(read(&path).unwrap()["user"][id], json!("slash"));

            fs::remove_file(&lock).unwrap();
        }
        let options = definition(id)["options"].as_array().unwrap();
        assert_eq!(options.len(), 2);
        assert_eq!(options[0]["value"], "slash");
        assert_eq!(options[1]["value"], DOT_OR_BACKTICK);
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn folder_discovery_roundtrips_by_root_and_rejects_a_stale_window() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory = std::env::temp_dir().join(format!("texzi-rules-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let a = directory.join("one");
        let b = directory.join("two");
        let left = Settings::with_path(Some(path.clone()));
        let stale = Settings::with_path(Some(path.clone()));
        let value = crate::quick_open::FolderRules {
            max_scan_files: 20,
            exclude_globs: vec!["*.json".into()],
        };
        assert!(left.save_folder_rules(&a, &Default::default(), &value));
        assert!(!stale.save_folder_rules(&a, &Default::default(), &Default::default()));
        let reopened = Settings::with_path(Some(path.clone()));
        assert_eq!(reopened.folder_rules(&directory.join("ONE")), value);
        assert_eq!(reopened.folder_rules(&b), Default::default());
        write(&path, |data| {
            data["folderDiscovery"][discovery_key(&a)]["future"] = json!(42);
            Ok(())
        })
        .unwrap();
        assert!(reopened.save_folder_rules(&a, &value, &Default::default()));
        assert_eq!(reopened.folder_rules(&a), Default::default());
        assert_eq!(
            read(&path).unwrap()["folderDiscovery"][discovery_key(&a)]["future"],
            json!(42)
        );
        write(&path, |data| {
            data["folderDiscovery"][discovery_key(&a)]["excludeGlobs"] = json!("*.json");
            Ok(())
        })
        .unwrap();
        let malformed = Settings::with_path(Some(path));
        assert!(malformed.folder_rules(&a).compile().is_none());
        assert_eq!(malformed.folder_rules(&b), Default::default());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn separate_writes_merge_without_dropping_unrecognized_fields() {
        let directory =
            std::env::temp_dir().join(format!("texzi-settings-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        fs::write(&path, br#"{"user":{"future.preference":1},"folders":{}}"#).unwrap();
        write(&path, |data| change(data, THEME, None, Some(json!("dark")))).unwrap();
        write(&path, |data| change(data, FONT_SIZE, None, Some(json!(19)))).unwrap();
        let data = write(&path, |data| change(data, THEME, None, None)).unwrap();
        assert_eq!(
            data["user"],
            json!({"future.preference": 1, "editor.fontSize": 19})
        );
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn paging_controls_validate_persist_inherit_and_reset_using_the_real_registry() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let folder = Path::new(r"C:\texzi-paging-settings-workspace");
        let directory =
            std::env::temp_dir().join(format!("texzi-paging-prefs-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        fs::write(
            &path,
            br#"{"version":1,"user":{"future.pref":3},"folders":{}}"#,
        )
        .unwrap();
        for (id, default, user, local, invalid) in [
            (HUGE_FILE_THRESHOLD, 200, 50, 256, 257),
            (PAGED_PREVIEW_LINES, 1000, 1, 10000, 10001),
        ] {
            assert!(ENABLED.contains(&id));
            let prefs = Settings::with_path(Some(path.clone()));
            assert_eq!(prefs.effective(id, Some(folder)), (json!(default), "默认"));
            assert!(prefs.apply(id, None, Some(json!(user))));
            assert!(prefs.apply(id, Some(folder), Some(json!(local))));
            assert!(!prefs.apply(id, Some(folder), Some(json!(invalid))));
            assert!(!prefs.apply(id, Some(folder), Some(json!(1.5))));
            let reopened = Settings::with_path(Some(path.clone()));
            assert_eq!(
                reopened.effective(id, Some(folder)),
                (json!(local), "当前文件夹")
            );
            assert!(reopened.apply(id, Some(folder), None));
            assert_eq!(reopened.effective(id, Some(folder)), (json!(user), "用户"));
            assert!(reopened.apply(id, None, None));
            assert_eq!(
                Settings::with_path(Some(path.clone()))
                    .effective(id, None)
                    .0,
                json!(default)
            );
        }
        assert_eq!(read(&path).unwrap()["user"], json!({"future.pref":3}));
        fs::remove_file(&path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn bookshelf_divider_preference_reopens_with_the_same_user_ratio() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-bookshelf-share-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        fs::write(&path, br#"{"user":{"future.preference":1},"folders":{}}"#).unwrap();
        let settings = Settings::with_path(Some(path.clone()));
        let key = BOOKSHELF_DESK_SHARE;
        assert_eq!(settings.effective(key, None), (json!(380), "默认"));
        assert!(!ENABLED.contains(&key));
        assert!(!settings.apply(key, None, Some(json!(1001))));
        assert!(!settings.apply(key, Some(&directory), Some(json!(600))));
        assert!(settings.apply(key, None, Some(json!(625))));
        assert_eq!(
            Settings::with_path(Some(path.clone())).effective(key, None),
            (json!(625), "用户")
        );
        assert_eq!(read(&path).unwrap()["user"]["future.preference"], json!(1));
        fs::remove_file(&path).unwrap();
        fs::remove_file(directory.join("settings.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn failed_enum_write_retries_only_in_the_original_folder() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let directory =
            std::env::temp_dir().join(format!("texzi-settings-retry-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let lock = directory.join("settings.lock");
        fs::create_dir(&lock).unwrap();
        let settings = Settings::with_path(Some(path.clone()));
        let old = Path::new(r"C:\texzi-test\old-root");
        let other = Path::new(r"C:\texzi-test\other-root");

        assert!(!settings.apply(WRAP_TEXT, Some(old), Some(json!("off"))));
        assert_eq!(settings.effective(WRAP_TEXT, Some(old)).0, json!("on"));
        fs::remove_dir(&lock).unwrap();
        settings.refresh();
        assert!(settings.error.get().is_some());
        assert!(settings.pending_for_scope(Some(other)).is_empty());
        let pending = settings.pending_for_scope(Some(old)).pop().unwrap();
        assert!(!settings.retry(&pending, Some(other)));
        assert!(!path.exists());
        assert!(settings.retry(&pending, Some(old)));
        assert_eq!(settings.effective(WRAP_TEXT, Some(old)).0, json!("off"));
        assert_eq!(settings.effective(WRAP_TEXT, Some(other)).0, json!("on"));
        assert!(settings.pending_for_scope(Some(old)).is_empty());
        assert_eq!(
            effective(&read(&path).unwrap(), WRAP_TEXT, Some(old)).0,
            json!("off")
        );

        fs::remove_file(path).unwrap();
        fs::remove_file(lock).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

pub struct Settings {
    shortcuts: Memo<crate::shortcuts::Shortcuts>,
    path: Option<PathBuf>,
    data: Signal<Value>,
    pending: Signal<Vec<PendingWrite>>,
    pub error: Signal<Option<String>>,
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct UpdatePreferences {
    pub last_check: Option<u64>,
    pub skipped_version: Option<String>,
    pub reminder: Option<UpdateReminder>,
    pub awaiting_result: Option<UpdateAttempt>,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct UpdateReminder {
    pub version: String,
    pub after: u64,
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct UpdateAttempt {
    pub staging_directory: String,
    pub version: [u16; 4],
    pub started: u64,
    pub family: String,
    pub window: String,
    pub worker_pid: u32,
    pub worker_created: u64,
    pub helper: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_written: Option<bool>,
}

#[derive(Clone, PartialEq)]
pub struct PendingWrite {
    id: String,
    root: Option<PathBuf>,
    value: Option<Value>,
}

impl PendingWrite {
    pub fn label(&self) -> String {
        let setting = definition(&self.id);
        let name = crate::i18n::registry_text(
            &format!("setting.{}.name", self.id),
            setting["name"].as_str().unwrap(),
        );
        let value = self.value.as_ref().map_or_else(
            || crate::i18n::text("common.reset").into(),
            |value| {
                setting["options"]
                    .as_array()
                    .and_then(|options| options.iter().find(|option| &option["value"] == value))
                    .and_then(|option| option["label"].as_str())
                    .or_else(|| value.as_str())
                    .map_or_else(|| value.to_string(), str::to_owned)
            },
        );
        crate::i18n::format("settings.retrySave", &[("name", &name), ("value", &value)])
    }
}

pub(crate) fn automatic_restore_enabled() -> bool {
    std::env::var_os("LOCALAPPDATA").is_some_and(|base| {
        restore_enabled_at(&PathBuf::from(base).join("texzi").join("settings.json"))
    })
}

fn restore_enabled_at(path: &Path) -> bool {
    // Match a fresh Settings instance. Its refresh reports a read error
    // without replacing the initial defaults or modifying the broken file.
    let data = read(path).unwrap_or_else(|_| empty());
    effective(&data, RESTORE, None).0 == true
}

impl Settings {
    pub fn new() -> Self {
        let path = if cfg!(test) {
            None
        } else {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("texzi").join("settings.json"))
        };
        Self::with_path(path)
    }

    fn with_path(path: Option<PathBuf>) -> Self {
        let data = signal(empty());
        let settings = Self {
            path,
            shortcuts: computed(move || data.with(crate::shortcuts::Shortcuts::read)),
            data,
            pending: signal(Vec::new()),
            error: signal(None),
        };
        settings.refresh();
        settings
    }

    #[cfg(test)]
    pub(crate) fn update_fixture(path: PathBuf) -> Self {
        Self::with_path(Some(path))
    }

    pub fn refresh(&self) {
        if let Some(path) = &self.path {
            match read(path) {
                Ok(data) => {
                    // Reads already interpret the old shortcuts. Normalize
                    // them with the next write instead of locking settings
                    // during startup or the refresh timer.
                    if self.data.get_untracked() != data {
                        self.data.set(data);
                    }
                    if self.pending.get_untracked().is_empty()
                        && self
                            .error
                            .get_untracked()
                            .is_some_and(|message| message.starts_with("无法读取设置"))
                    {
                        self.error.set(None);
                    }
                }
                Err(error) => {
                    let message = format!("无法读取设置：{error}");
                    if self.error.get_untracked().as_deref() != Some(message.as_str()) {
                        self.error.set(Some(message));
                    }
                }
            }
        }
    }

    pub fn watch(settings: &Rc<Self>, owner: Owner) {
        if settings.path.is_none() {
            return;
        }
        let weak = Rc::downgrade(settings);
        owner.run(|| {
            set_timeout(Duration::from_secs(1), move || {
                if let Some(settings) = weak.upgrade() {
                    settings.refresh();
                    Self::watch(&settings, owner);
                }
            })
        });
    }

    pub fn effective(&self, id: &str, root: Option<&Path>) -> (Value, &'static str) {
        self.data.with(|data| effective(data, id, root))
    }

    pub(crate) fn ui_language(&self) -> crate::i18n::Language {
        self.data
            .with(|data| crate::i18n::Language::from_setting(data["user"][UI_LANGUAGE].as_str()))
    }

    pub(crate) fn writing_templates<T: serde::de::DeserializeOwned>(&self) -> Vec<T> {
        self.data.with(|data| {
            serde_json::from_value(data["writingTemplates"].clone()).unwrap_or_default()
        })
    }

    pub(crate) fn edit_writing_templates<T: serde::de::DeserializeOwned + serde::Serialize>(
        &self,
        edit: impl FnOnce(&mut Vec<T>) -> bool,
    ) -> io::Result<bool> {
        let mut changed = false;
        let data = self.write_settings(|data| {
            let mut rows = match data.get("writingTemplates") {
                None => Vec::new(),
                Some(raw) => serde_json::from_value(raw.clone())?,
            };
            changed = edit(&mut rows);
            if changed {
                data["writingTemplates"] = serde_json::to_value(rows)?;
            }
            Ok(())
        })?;
        self.data.set(data);
        Ok(changed)
    }

    pub(crate) fn has_reading_marks(&self) -> bool {
        self.data.with_untracked(|data| {
            data["readingBookmarks"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
    }
    pub(crate) fn reading_marks<T: serde::de::DeserializeOwned>(&self) -> Vec<T> {
        self.data.with(|data| {
            serde_json::from_value(data["readingBookmarks"].clone()).unwrap_or_default()
        })
    }
    pub(crate) fn edit_reading_marks<T: serde::de::DeserializeOwned + serde::Serialize>(
        &self,
        edit: impl FnOnce(&mut Vec<T>) -> bool,
    ) -> io::Result<bool> {
        let mut changed = false;
        let data = self.write_settings(|data| {
            let mut rows = match data.get("readingBookmarks") {
                None => Vec::new(),
                Some(raw) => serde_json::from_value(raw.clone())?,
            };
            changed = edit(&mut rows);
            if changed {
                data["readingBookmarks"] = serde_json::to_value(rows)?;
            }
            Ok(())
        })?;
        self.data.set(data);
        Ok(changed)
    }

    pub(crate) fn update_preferences(&self) -> UpdatePreferences {
        self.data.with(read_update_preferences)
    }

    pub(crate) fn write_update_preferences(
        &self,
        edit: impl FnOnce(&mut UpdatePreferences),
    ) -> io::Result<()> {
        let data = self.write_settings(|data| {
            let mut preferences = read_update_preferences(data);
            edit(&mut preferences);
            data["updateState"] = serde_json::to_value(preferences)?;
            Ok(())
        })?;
        self.data.set(data);
        Ok(())
    }

    pub(super) fn palette(&self) -> PaletteId {
        self.effective(PALETTE, None)
            .0
            .as_str()
            .map(PaletteId::from_key)
            .unwrap_or_default()
    }

    pub(super) fn reset_appearance(&self) -> bool {
        match self.write_settings(|data| {
            change(data, THEME, None, None)?;
            change(data, PALETTE, None, None)
        }) {
            Ok(data) => {
                self.pending.update(|pending| {
                    pending.retain(|entry| {
                        entry.root.is_some() || !matches!(entry.id.as_str(), THEME | PALETTE)
                    });
                });
                self.data.set(data);
                self.error.set(None);
                true
            }
            Err(error) => {
                self.error
                    .set(Some(format!("未能恢复默认外观：{error}。请重试。")));
                false
            }
        }
    }

    pub fn pending_for_scope(&self, root: Option<&Path>) -> Vec<PendingWrite> {
        self.pending.with(|pending| {
            pending
                .iter()
                .filter(|entry| entry.root.as_deref() == root)
                .cloned()
                .collect()
        })
    }

    pub fn retry(&self, pending: &PendingWrite, root: Option<&Path>) -> bool {
        if pending.root.as_deref() != root {
            self.error
                .set(Some(crate::i18n::text("settings.retryScope").into()));
            return false;
        }
        if !self.pending.get_untracked().contains(pending) {
            return false;
        }
        self.apply(&pending.id, pending.root.as_deref(), pending.value.clone())
    }

    pub fn apply(&self, id: &str, root: Option<&Path>, value: Option<Value>) -> bool {
        let spec = definition(id);
        let name = crate::i18n::registry_text(
            &format!("setting.{id}.name"),
            spec["name"].as_str().unwrap(),
        );
        if root.is_some() && !folder_supported(id) {
            self.error.set(Some(crate::i18n::format(
                "settings.only",
                &[("name", &name)],
            )));
            return false;
        }
        if value.as_ref().is_some_and(|value| !validate(id, value)) {
            let instruction = match spec["type"].as_str() {
                Some("integer") => crate::i18n::format(
                    "settings.integer",
                    &[("min", &spec["min"]), ("max", &spec["max"])],
                ),
                Some("string") => crate::i18n::text("settings.family").into(),
                _ => crate::i18n::text("settings.choose").into(),
            };
            self.error.set(Some(format!("{name}：{instruction}")));
            return false;
        }
        let result = self.write_settings(|data| change(data, id, root, value.clone()));
        self.pending.update(|pending| {
            pending.retain(|entry| entry.id != id || entry.root.as_deref() != root);
            if result.is_err() {
                pending.push(PendingWrite {
                    id: id.into(),
                    root: root.map(Path::to_owned),
                    value,
                });
            }
        });
        match result {
            Ok(data) => {
                self.data.set(data);
                self.error.set(None);
                true
            }
            Err(error) => {
                self.error.set(Some(crate::i18n::format(
                    "settings.writeFailed",
                    &[("error", &error)],
                )));
                false
            }
        }
    }

    pub(crate) fn folder_rules(&self, root: &Path) -> crate::quick_open::FolderRules {
        self.data.with(|data| {
            read_folder_rules(data, root).unwrap_or_else(|| {
                // Malformed persisted rules must never broaden a search or a
                // replacement to files that might have been explicitly excluded.
                crate::quick_open::FolderRules {
                    max_scan_files: 0,
                    exclude_globs: Vec::new(),
                }
            })
        })
    }

    pub(crate) fn save_folder_rules(
        &self,
        root: &Path,
        before: &crate::quick_open::FolderRules,
        next: &crate::quick_open::FolderRules,
    ) -> bool {
        if next.compile().is_none() || !root.is_absolute() {
            self.error
                .set(Some(crate::i18n::text("folders.invalid").into()));
            return false;
        }
        let result = self.write_settings(|data| {
            if read_folder_rules(data, root).as_ref() != Some(before) {
                return Err(io::Error::other(crate::i18n::text("folders.changed")));
            }
            let map = data
                .as_object_mut()
                .unwrap()
                .entry("folderDiscovery")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| io::Error::other(crate::i18n::text("folders.invalid")))?;
            let key = discovery_key(root);
            if next == &crate::quick_open::FolderRules::default()
                && map.get(&key).is_none_or(|saved| {
                    saved.as_object().is_some_and(|fields| {
                        fields
                            .keys()
                            .all(|k| matches!(k.as_str(), "maxScanFiles" | "excludeGlobs"))
                    })
                })
            {
                map.remove(&key);
            } else {
                let value = map.entry(key).or_insert_with(|| json!({}));
                value["maxScanFiles"] = json!(next.max_scan_files);
                value["excludeGlobs"] = json!(next.exclude_globs);
            }
            Ok(())
        });
        match result {
            Ok(data) => {
                self.data.set(data);
                self.error.set(None);
                true
            }
            Err(error) => {
                self.error.set(Some(crate::i18n::format(
                    "settings.writeFailed",
                    &[("error", &error)],
                )));
                false
            }
        }
    }

    pub(crate) fn app_shortcuts(&self) -> crate::shortcuts::Shortcuts {
        self.shortcuts.get()
    }

    pub(crate) fn shortcut_hint(&self, id: &str) -> Option<String> {
        self.shortcuts
            .with(|keys| keys.labels(id).into_iter().next())
    }

    pub(crate) fn save_shortcuts(
        &self,
        before: &crate::shortcuts::Shortcuts,
        next: &crate::shortcuts::Shortcuts,
    ) -> bool {
        match self.write_settings(|data| {
            if crate::shortcuts::Shortcuts::read(data) != *before {
                return Err(io::Error::other(crate::i18n::text("shortcuts.stale")));
            }
            data["appShortcuts"] = next.overrides();
            if crate::shortcuts::Shortcuts::read(data) != *next {
                return Err(io::Error::other(crate::i18n::text(
                    "shortcuts.invalidBinding",
                )));
            }
            Ok(())
        }) {
            Ok(data) => {
                self.data.set(data);
                self.error.set(None);
                true
            }
            Err(error) => {
                self.error.set(Some(crate::i18n::format(
                    "settings.writeFailed",
                    &[("error", &error)],
                )));
                false
            }
        }
    }

    fn write_settings(&self, edit: impl FnOnce(&mut Value) -> io::Result<()>) -> io::Result<Value> {
        match &self.path {
            Some(path) => write(path, edit),
            None if cfg!(test) => {
                let mut data = self.data.get();
                edit(&mut data).map(|()| data)
            }
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "未找到本机应用数据目录",
            )),
        }
    }
}

fn discovery_key(root: &Path) -> String {
    // Workspace roots are canonical when opened. Match the existing recent
    // workspace identity, including a round-trip key for non-Unicode paths.
    let normalized: PathBuf = root.components().collect();
    folder_key(&normalized).to_ascii_lowercase()
}
fn read_folder_rules(data: &Value, root: &Path) -> Option<crate::quick_open::FolderRules> {
    let Some(rules) = data.get("folderDiscovery") else {
        return Some(Default::default());
    };
    match rules.as_object()?.get(&discovery_key(root)) {
        Some(value) => serde_json::from_value(value.clone()).ok(),
        None => Some(Default::default()),
    }
}

fn read_update_preferences(data: &Value) -> UpdatePreferences {
    serde_json::from_value(data["updateState"].clone()).unwrap_or_default()
}
