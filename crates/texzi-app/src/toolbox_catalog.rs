//! The text toolbox catalog. The toolbox, command palette, shortcut table and
//! availability checks all read this one list, keyed by stable command id.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Selection,
    Lines,
    Clean,
    Characters,
    Build,
    Find,
    Format,
}

impl Group {
    pub(crate) const ALL: [Self; 7] = [
        Self::Selection,
        Self::Lines,
        Self::Clean,
        Self::Characters,
        Self::Build,
        Self::Find,
        Self::Format,
    ];

    /// Names the group in saved settings.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Selection => "selection",
            Self::Lines => "lines",
            Self::Clean => "clean",
            Self::Characters => "characters",
            Self::Build => "build",
            Self::Find => "find",
            Self::Format => "format",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        crate::i18n::text(match self {
            Self::Selection => "toolbox.group.selection",
            Self::Lines => "toolbox.group.lines",
            Self::Clean => "toolbox.group.clean",
            Self::Characters => "toolbox.group.characters",
            Self::Build => "toolbox.group.build",
            Self::Find => "toolbox.group.find",
            Self::Format => "toolbox.group.format",
        })
    }

    /// Caption that still fits above the two-column icon grid.
    pub(crate) fn short(self) -> &'static str {
        crate::i18n::text(match self {
            Self::Selection => "toolbox.short.selection",
            Self::Lines => "toolbox.short.lines",
            Self::Clean => "toolbox.short.clean",
            Self::Characters => "toolbox.short.characters",
            Self::Build => "toolbox.short.build",
            Self::Find => "toolbox.short.find",
            Self::Format => "toolbox.short.format",
        })
    }
}

/// `More` commands stay behind the group's "N more" row until it is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    Core,
    More,
}

/// What the active document must offer before the command can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Needs {
    Nothing,
    Selection,
    Cursors,
    Find,
    Json,
    DataFile,
}

/// How the command relates to the rich text view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    /// Works on physical source lines, so rich text must switch first.
    Plain,
    /// Rich text supports it inside one text block.
    Leaf,
    /// Plain text and rich text each have their own implementation.
    Semantic,
    /// Exists only for Markdown blocks in rich text.
    Rich,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tool {
    pub(crate) id: &'static str,
    /// Chinese catalog name. Localized names live under `command.<id>`.
    pub(crate) name: &'static str,
    pub(crate) group: Group,
    pub(crate) tier: Tier,
    pub(crate) needs: Needs,
    pub(crate) view: View,
    pub(crate) icon: &'static str,
}

impl Tool {
    pub(crate) fn title(&self) -> &'static str {
        // The full names of the heading commands belong to their owner. The
        // toolbox only has a short label for its narrow rows.
        let key = if heading(self.id) {
            format!("toolbox.short.{}", self.id.trim_start_matches("texzi."))
        } else {
            format!("command.{}", self.id)
        };
        crate::i18n::registry_text(&key, self.name)
    }

    /// Whether some module runs the command. `rich_commands` alone owns the
    /// heading commands: until it handles them, their rows only explain that
    /// they are unavailable, and nothing here registers or runs them.
    pub(crate) fn registered(&self) -> bool {
        !heading(self.id) || crate::rich_commands::handles(self.id)
    }

    /// Text commands that rich text could offer once `#330` provides a
    /// transaction that keeps the source bytes. Until then they run in plain
    /// text, which the reason says. Do not emulate them on the rich document.
    pub(crate) fn waits_for_rich_text(&self) -> bool {
        matches!(
            self.id,
            "texzi.selection.expand"
                | "texzi.selection.shrink"
                | "texzi.text.sortItems"
                | "texzi.text.width"
                | "texzi.text.punct"
                | "texzi.text.wrap"
                | "texzi.text.snippets"
        )
    }
}

pub(crate) fn heading(id: &str) -> bool {
    heading_level(id).is_some()
}

pub(crate) fn heading_level(id: &str) -> Option<u8> {
    let level = id.strip_prefix("texzi.markdown.heading")?.parse().ok()?;
    (1..=6).contains(&level).then_some(level)
}

const fn tool(
    id: &'static str,
    name: &'static str,
    group: Group,
    tier: Tier,
    needs: Needs,
    view: View,
    icon: &'static str,
) -> Tool {
    Tool {
        id,
        name,
        group,
        tier,
        needs,
        view,
        icon,
    }
}

/// Always shown above the groups. They keep the platform's own shortcuts.
pub(crate) const BASE: [(&str, &str); 6] = [
    ("texzi.edit.undo", "undo"),
    ("texzi.edit.redo", "redo"),
    ("texzi.edit.cut", "cut"),
    ("texzi.edit.copy", "copy"),
    ("texzi.edit.paste", "paste"),
    ("texzi.edit.selectAll", "select-all"),
];

pub(crate) const DEFAULT_PINS: [&str; 6] = [
    "texzi.edit.moveLineDown",
    "texzi.edit.copyLineDown",
    "texzi.text.sortAsc",
    "texzi.text.dedupe",
    "texzi.text.number",
    "texzi.find.open",
];

use Group::{Build, Characters, Clean, Find, Format, Lines, Selection};
use Needs::{Cursors, DataFile, Json, Nothing};
use Tier::{Core, More};
use View::{Any, Leaf, Plain, Rich, Semantic};

#[rustfmt::skip]
pub(crate) const TOOLS: &[Tool] = &[
    tool("texzi.selection.word", "选择当前词", Selection, Core, Nothing, Leaf, "whole-word"),
    // Rich text has no physical lines. There the command first switches to plain
    // text and then selects the source line at the caret, and its row says so.
    tool("texzi.selection.line", "选择当前行", Selection, Core, Nothing, Semantic, "select-line"),
    tool("texzi.selection.paragraph", "选择当前段落", Selection, Core, Nothing, Leaf, "select-line"),
    tool("texzi.multicursor.addNext", "选择下一个相同内容", Selection, Core, Nothing, Plain, "match-add-next"),
    tool("texzi.multicursor.addPrevious", "选择上一个相同内容", Selection, Core, Nothing, Plain, "match-add-prev"),
    tool("texzi.multicursor.selectAllOccurrences", "选择所有相同内容", Selection, Core, Nothing, Plain, "match-select-all"),
    tool("texzi.multicursor.above", "在上方添加光标", Selection, Core, Nothing, Plain, "cursor-add-above"),
    tool("texzi.multicursor.below", "在下方添加光标", Selection, Core, Nothing, Plain, "cursor-add-below"),
    tool("texzi.multicursor.removeLast", "移除最近添加的光标", Selection, Core, Cursors, Plain, "cursor-remove"),
    tool("texzi.multicursor.undo", "撤销上次选区", Selection, Core, Nothing, Plain, "cursor-undo"),
    tool("texzi.multicursor.clear", "清除额外选区", Selection, Core, Cursors, Plain, "cursor-clear"),
    tool("texzi.selection.brackets", "选择括号或引号内", Selection, More, Nothing, Leaf, "selection-filter"),
    tool("texzi.selection.expand", "扩大选区", Selection, More, Nothing, Plain, "selection-filter"),
    tool("texzi.selection.shrink", "缩小选区", Selection, More, Needs::Selection, Plain, "selection-filter"),
    tool("texzi.multicursor.lineEnds", "按行拆成多光标", Selection, More, Needs::Selection, Plain, "cursor-add-below"),
    tool("texzi.selection.column", "矩形列选区", Selection, More, Nothing, Plain, "col-insert-right"),
    tool("texzi.navigation.lastEdit", "转到上一编辑位置", Selection, More, Nothing, Any, "history"),
    tool("texzi.edit.moveLineUp", "上移行", Lines, Core, Nothing, Plain, "move-line-up"),
    tool("texzi.edit.moveLineDown", "下移行", Lines, Core, Nothing, Plain, "move-line-down"),
    tool("texzi.edit.copyLineUp", "向上复制行", Lines, Core, Nothing, Plain, "duplicate-line-up"),
    tool("texzi.edit.copyLineDown", "向下复制行", Lines, Core, Nothing, Plain, "duplicate-line-down"),
    tool("texzi.edit.deleteLine", "删除整行", Lines, Core, Nothing, Plain, "delete-line"),
    tool("texzi.edit.insertLineAbove", "在上方插入空行", Lines, Core, Nothing, Plain, "insert-line-above"),
    tool("texzi.edit.insertLineBelow", "在下方插入空行", Lines, Core, Nothing, Plain, "insert-line-below"),
    tool("texzi.edit.joinLines", "合并行", Lines, Core, Needs::Selection, Plain, "join-lines"),
    tool("texzi.edit.indent", "增加缩进", Lines, Core, Nothing, Semantic, "indent-increase"),
    tool("texzi.edit.outdent", "减少缩进", Lines, Core, Nothing, Semantic, "indent-decrease"),
    tool("texzi.text.splitLines", "按分隔符拆成多行", Lines, More, Needs::Selection, Plain, "line-ending"),
    tool("texzi.text.reflow", "按宽度重排段落", Lines, More, Nothing, Plain, "word-wrap"),
    tool("texzi.text.moveParagraphUp", "上移段落", Lines, More, Nothing, Plain, "move-line-up"),
    tool("texzi.text.moveParagraphDown", "下移段落", Lines, More, Nothing, Plain, "move-line-down"),
    tool("texzi.markdown.moveBlockUp", "上移 Markdown 块", Lines, More, Nothing, Rich, "move-line-up"),
    tool("texzi.markdown.moveBlockDown", "下移 Markdown 块", Lines, More, Nothing, Rich, "move-line-down"),
    tool("texzi.text.copyParagraph", "复制段落到下方", Lines, More, Nothing, Plain, "duplicate-line-down"),
    tool("texzi.text.sortAsc", "升序排序", Clean, Core, Nothing, Plain, "sort-ascending"),
    tool("texzi.text.sortDesc", "降序排序", Clean, Core, Nothing, Plain, "sort-descending"),
    tool("texzi.text.sortNatural", "自然数排序", Clean, Core, Nothing, Plain, "sort-ascending"),
    tool("texzi.text.sortIgnoreCase", "忽略大小写排序", Clean, Core, Nothing, Plain, "match-case"),
    tool("texzi.text.dedupe", "稳定去重", Clean, Core, Nothing, Plain, "dedupe-lines"),
    tool("texzi.text.removeBlank", "删除空行", Clean, Core, Nothing, Plain, "delete-line"),
    tool("texzi.text.collapseBlank", "合并连续空行", Clean, Core, Nothing, Plain, "join-lines"),
    tool("texzi.text.trimEnd", "去除行尾空白", Clean, Core, Nothing, Plain, "trim-trailing"),
    tool("texzi.text.reverse", "反转行顺序", Clean, More, Nothing, Plain, "sync-scroll"),
    tool("texzi.text.sortItems", "按分隔符排序去重", Clean, More, Needs::Selection, Plain, "sort-ascending"),
    tool("texzi.text.filterLines", "提取或过滤匹配行", Clean, More, Nothing, Plain, "selection-filter"),
    tool("texzi.text.trimChars", "删除行首尾字符", Clean, More, Nothing, Plain, "trim-trailing"),
    tool("texzi.text.upper", "转为大写", Characters, Core, Needs::Selection, Leaf, "case-upper"),
    tool("texzi.text.lower", "转为小写", Characters, Core, Needs::Selection, Leaf, "case-lower"),
    tool("texzi.text.title", "首字母大写", Characters, Core, Needs::Selection, Leaf, "match-case"),
    tool("texzi.text.snake", "snake_case", Characters, Core, Needs::Selection, Leaf, "text-transform"),
    tool("texzi.text.camel", "camelCase", Characters, Core, Needs::Selection, Leaf, "text-transform"),
    tool("texzi.text.pascal", "PascalCase", Characters, Core, Needs::Selection, Leaf, "text-transform"),
    tool("texzi.text.kebab", "kebab-case", Characters, Core, Needs::Selection, Leaf, "text-transform"),
    tool("texzi.text.upperSnake", "UPPER_SNAKE_CASE", Characters, Core, Needs::Selection, Leaf, "text-transform"),
    tool("texzi.text.width", "全角半角互转", Characters, More, Needs::Selection, Plain, "space-cjk"),
    tool("texzi.text.punct", "中英文标点互转", Characters, More, Needs::Selection, Plain, "quote"),
    tool("texzi.text.unicode", "Unicode 规范化", Characters, More, Needs::Selection, Plain, "language-code"),
    tool("texzi.text.tabs", "Tab 与空格转换", Characters, More, Nothing, Plain, "indent-increase"),
    tool("texzi.text.affix", "添加或移除前后缀", Build, Core, Nothing, Plain, "affix-lines"),
    tool("texzi.text.number", "递增编号", Build, Core, Nothing, Plain, "list-ordered"),
    tool("texzi.text.joinWith", "用分隔符连接", Build, Core, Needs::Selection, Plain, "join-lines"),
    tool("texzi.text.wrap", "用内容包裹", Build, Core, Needs::Selection, Plain, "wrap-selection"),
    tool("texzi.text.columnInsert", "按列插入或替换", Build, More, Nothing, Plain, "col-insert-right"),
    tool("texzi.text.regexExtract", "提取正则捕获组", Build, More, Nothing, Plain, "regex"),
    tool("texzi.text.insertDate", "插入日期时间", Build, More, Nothing, Leaf, "history"),
    tool("texzi.text.insertUuid", "插入 UUID", Build, More, Nothing, Leaf, "plus"),
    tool("texzi.text.snippets", "本地常用片段", Build, More, Nothing, Plain, "file-plus"),
    tool("texzi.find.open", "查找与替换", Find, Core, Nothing, Any, "search"),
    tool("texzi.find.toggleCase", "区分大小写", Find, Core, Needs::Find, Any, "match-case"),
    tool("texzi.find.toggleWholeWord", "全词匹配", Find, Core, Needs::Find, Any, "whole-word"),
    tool("texzi.find.toggleRegex", "正则表达式", Find, Core, Needs::Find, Any, "regex"),
    tool("texzi.find.toggleSelection", "仅在选区中查找", Find, Core, Needs::Find, Any, "selection-filter"),
    tool("texzi.find.selectAllMatches", "选中全部匹配", Find, Core, Needs::Find, Plain, "match-select-all"),
    tool("texzi.text.regexReplace", "批量替换并预览", Find, Core, Nothing, Plain, "replace"),
    tool("texzi.find.copyMatches", "复制全部匹配", Find, More, Needs::Find, Any, "copy"),
    tool("texzi.find.copyMatchingLines", "复制所有匹配行", Find, More, Needs::Find, Any, "select-line"),
    tool("texzi.compare.open", "剪贴板与选区比较", Find, More, Nothing, Any, "compare-docs"),
    tool("texzi.tools.formatDocument", "格式化文档", Format, Core, DataFile, Plain, "file-code"),
    tool("texzi.text.minifyJson", "压缩 JSON", Format, Core, Json, Plain, "minify"),
    tool("texzi.edit.pastePlain", "粘贴为纯文本", Format, Core, Nothing, Leaf, "paste-plain"),
    tool("texzi.markdown.paragraph", "正文段落", Format, More, Nothing, Rich, "markdown-doc"),
    tool("texzi.markdown.heading1", "一级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.heading2", "二级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.heading3", "三级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.heading4", "四级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.heading5", "五级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.heading6", "六级标题", Format, More, Nothing, Rich, "heading"),
    tool("texzi.markdown.bulletList", "无序列表", Format, More, Nothing, Rich, "list-unordered"),
    tool("texzi.markdown.orderedList", "有序列表", Format, More, Nothing, Rich, "list-ordered"),
    tool("texzi.markdown.taskList", "任务列表", Format, More, Nothing, Rich, "task-checkbox"),
    tool("texzi.markdown.blockquote", "引用", Format, More, Nothing, Rich, "quote"),
];

pub(crate) fn tool_by_id(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.id == id)
}

/// Search terms that the displayed name and id do not already cover.
pub(crate) fn keywords(tool: &Tool) -> Vec<String> {
    let mut terms = vec![tool.name.to_owned()];
    terms.extend(pinyin(tool.name));
    if let Some(level) = tool.id.strip_prefix("texzi.markdown.heading") {
        terms.push(format!("h{level}"));
    }
    terms
}

/// Full pinyin followed by its initials. Names without Han characters have
/// nothing to add.
fn pinyin(name: &str) -> Vec<String> {
    let (mut full, mut initials) = (String::new(), String::new());
    let mut in_word = false;
    for ch in name.chars() {
        if let Some((sound, _)) = PINYIN.iter().find(|(_, chars)| chars.contains(ch)) {
            full.push_str(sound);
            initials.push_str(&sound[..1]);
            in_word = false;
        } else if ch.is_ascii_alphanumeric() {
            let ch = ch.to_ascii_lowercase();
            full.push(ch);
            if !in_word {
                initials.push(ch);
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    if name.is_ascii() {
        return Vec::new();
    }
    vec![full, initials]
}

/// Only the characters used by catalog names, in the reading used there.
#[rustfmt::skip]
const PINYIN: &[(&str, &str)] = &[
    ("an", "按"),
    ("bai", "白"),
    ("ban", "半板"),
    ("bao", "包"),
    ("ben", "本"),
    ("bi", "比"),
    ("bian", "编"),
    ("biao", "标表"),
    ("bing", "并"),
    ("bu", "捕部"),
    ("cha", "插查"),
    ("chai", "拆"),
    ("chang", "常"),
    ("che", "撤"),
    ("cheng", "成"),
    ("chong", "重"),
    ("chu", "除"),
    ("chun", "纯"),
    ("ci", "次词"),
    ("da", "大达"),
    ("dang", "当档"),
    ("dao", "到"),
    ("de", "的"),
    ("di", "地递"),
    ("dian", "点"),
    ("ding", "定"),
    ("du", "度"),
    ("duan", "段"),
    ("duo", "多"),
    ("e", "额"),
    ("er", "二"),
    ("fan", "反范"),
    ("fang", "方"),
    ("fen", "分"),
    ("fu", "复符"),
    ("ge", "个格隔"),
    ("guang", "光"),
    ("gui", "规"),
    ("guo", "裹过"),
    ("hang", "行"),
    ("hao", "号"),
    ("he", "合"),
    ("hou", "后"),
    ("hu", "互忽"),
    ("hua", "化"),
    ("huan", "换"),
    ("huo", "或获"),
    ("ji", "级辑"),
    ("jia", "加"),
    ("jian", "减剪间"),
    ("jiang", "降"),
    ("jiao", "角较"),
    ("jie", "接"),
    ("jin", "仅近进"),
    ("ju", "矩"),
    ("kong", "空"),
    ("kuai", "块"),
    ("kuan", "宽"),
    ("kuo", "扩括"),
    ("lan", "览"),
    ("lian", "连"),
    ("liang", "量"),
    ("lie", "列"),
    ("liu", "六"),
    ("luo", "落"),
    ("lv", "滤"),
    ("lve", "略"),
    ("mu", "母"),
    ("nei", "内"),
    ("pai", "排"),
    ("pei", "配"),
    ("pi", "匹批"),
    ("pian", "片"),
    ("qi", "期"),
    ("qian", "前"),
    ("qie", "切"),
    ("qing", "清"),
    ("qu", "区去取"),
    ("quan", "全"),
    ("ran", "然"),
    ("ren", "任"),
    ("ri", "日"),
    ("rong", "容"),
    ("ru", "入"),
    ("san", "三"),
    ("shan", "删"),
    ("shang", "上"),
    ("shao", "少"),
    ("sheng", "升"),
    ("shi", "式时"),
    ("shou", "首"),
    ("shu", "数"),
    ("shun", "顺"),
    ("si", "四"),
    ("suo", "所缩"),
    ("ti", "提替题"),
    ("tian", "添"),
    ("tie", "贴"),
    ("tong", "同"),
    ("wai", "外"),
    ("wei", "为位尾"),
    ("wen", "文稳"),
    ("wu", "五务无"),
    ("xia", "下"),
    ("xiang", "向相"),
    ("xiao", "小销"),
    ("xie", "写"),
    ("xing", "形"),
    ("xu", "序续"),
    ("xuan", "选"),
    ("ya", "压"),
    ("yi", "一移"),
    ("yin", "引"),
    ("ying", "英"),
    ("yong", "用"),
    ("you", "有"),
    ("yu", "与预"),
    ("zai", "在"),
    ("ze", "则择"),
    ("zeng", "增"),
    ("zhan", "粘"),
    ("zhao", "找"),
    ("zheng", "整正"),
    ("zhi", "制置"),
    ("zhong", "中"),
    ("zhuan", "转"),
    ("zhui", "缀"),
    ("zi", "字自"),
    ("zu", "组"),
    ("zui", "最"),
    ("zuo", "做"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_matches_the_approved_command_counts() {
        assert_eq!(TOOLS.len(), 91);
        let ids: BTreeSet<_> = TOOLS.iter().map(|tool| tool.id).collect();
        assert_eq!(ids.len(), 91);
        let counts = Group::ALL.map(|group| TOOLS.iter().filter(|t| t.group == group).count());
        assert_eq!(counts, [17, 17, 12, 12, 9, 10, 14]);
        assert_eq!(TOOLS.iter().filter(|t| t.tier == Core).count(), 51);
        assert!(DEFAULT_PINS.iter().all(|id| ids.contains(id)));
        assert!(BASE.iter().all(|(id, _)| !ids.contains(id)));
    }

    #[test]
    fn every_command_is_registered_supported_and_draws_an_imported_icon() {
        let commands = crate::native_menu::commands();
        for (id, icon) in TOOLS.iter().map(|tool| (tool.id, tool.icon)).chain(BASE) {
            let registered = tool_by_id(id).is_none_or(Tool::registered);
            let found = commands.iter().filter(|c| c.id == id).count();
            assert_eq!(found, usize::from(registered), "{id}");
            assert_eq!(crate::app_shell::supported(id), registered, "{id}");
            assert!(crate::origami_icons::exists(icon), "{id}");
        }
        let bindable = crate::shortcuts::defaults();
        for tool in TOOLS {
            let id = tool.id;
            assert_eq!(bindable.contains_key(id), tool.registered(), "{id}");
            if let Some(upstream) = crate::origami_icons::command_icon(tool.id) {
                assert_eq!(tool.icon, upstream, "{}", tool.id);
            }
        }
    }

    #[test]
    fn heading_rows_keep_short_labels_and_leave_the_commands_to_their_owner() {
        let headings: Vec<_> = TOOLS.iter().filter(|tool| heading(tool.id)).collect();
        assert_eq!(headings.len(), 6);
        for tool in headings {
            assert_eq!(tool.title(), tool.name);
            assert_eq!(tool.registered(), crate::rich_commands::handles(tool.id));
        }
        let waiting = TOOLS.iter().filter(|tool| tool.waits_for_rich_text());
        assert!(waiting.clone().all(|tool| tool.view == Plain));
        assert_eq!(waiting.count(), 7);
    }

    #[test]
    fn names_are_searchable_by_pinyin_initials_and_heading_alias() {
        for tool in TOOLS.iter().filter(|tool| !tool.name.is_ascii()) {
            let han = tool.name.chars().filter(|c| !c.is_ascii()).count();
            let [_, initials] = pinyin(tool.name).try_into().unwrap();
            assert!(initials.len() >= han, "{} lacks pinyin", tool.name);
        }
        let terms = |id| keywords(tool_by_id(id).unwrap());
        assert!(terms("texzi.text.sortAsc").contains(&"shengxupaixu".to_owned()));
        assert!(terms("texzi.text.sortAsc").contains(&"sxpx".to_owned()));
        assert!(terms("texzi.markdown.heading6").contains(&"h6".to_owned()));
        assert!(terms("texzi.text.minifyJson").contains(&"yasuojson".to_owned()));
        assert_eq!(terms("texzi.text.snake"), ["snake_case"]);
    }
}
