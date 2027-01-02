//! Quiet 0.2.1 Markdown menu names and match terms (src/editor/menus.rs, MIT).
use super::{SlashItem, SlashKind, SlashKind::*};

impl SlashKind {
    pub(crate) fn origami_icon(self) -> &'static str {
        match self {
            Text => "markdown-doc",
            Heading(_) => "heading",
            Ordered => "list-ordered",
            Bullet => "list-unordered",
            Todo => "task-checkbox",
            Code => "code-block",
            Quote => "quote",
            Divider => "divider-hr",
            Link => "link",
            Image => "image",
            Table => "table-grid",
        }
    }
}

pub(super) fn items(query: &str, empty: bool) -> Vec<SlashItem> {
    let q = query.trim().to_lowercase();
    let catalog: &[(SlashKind, &str, &[&str])] = &[
        (
            Text,
            crate::i18n::text("slash.text"),
            &[
                "正文", "文字", "text", "zhengwen", "zw", "wenben", "wb", "wenzi", "wz",
            ],
        ),
        (
            Heading(1),
            crate::i18n::text("slash.heading1"),
            &[
                "yijibiaoti",
                "yjbt",
                "大标题",
                "标题1",
                "heading1",
                "header1",
                "h1",
            ],
        ),
        (
            Heading(2),
            crate::i18n::text("slash.heading2"),
            &[
                "erjibiaoti",
                "ejbt",
                "中标题",
                "标题2",
                "heading2",
                "header2",
                "h2",
            ],
        ),
        (
            Heading(3),
            crate::i18n::text("slash.heading3"),
            &[
                "sanjibiaoti",
                "sjbt",
                "小标题",
                "标题3",
                "heading3",
                "header3",
                "h3",
            ],
        ),
        (
            Heading(4),
            crate::i18n::text("slash.heading4"),
            &["sijibiaoti", "sjbt", "标题4", "heading4", "header4", "h4"],
        ),
        (
            Heading(5),
            crate::i18n::text("slash.heading5"),
            &["wujibiaoti", "wjbt", "标题5", "heading5", "header5", "h5"],
        ),
        (
            Heading(6),
            crate::i18n::text("slash.heading6"),
            &["liujibiaoti", "ljbt", "标题6", "heading6", "header6", "h6"],
        ),
        (
            Ordered,
            crate::i18n::text("slash.numberedList"),
            &["youxuliebiao", "yxlb", "numbered", "ordered", "list"],
        ),
        (
            Bullet,
            crate::i18n::text("slash.bulletedList"),
            &["wuxuliebiao", "wxlb", "bullet", "unordered", "list"],
        ),
        (
            Todo,
            crate::i18n::text("slash.task"),
            &["todo", "renwu", "rw"],
        ),
        (
            Code,
            crate::i18n::text("slash.codeBlock"),
            &["code", "daimakuai", "dmk"],
        ),
        (
            Quote,
            crate::i18n::text("slash.blockQuote"),
            &["quote", "yinyong", "yy", "cite"],
        ),
        (
            Divider,
            crate::i18n::text("slash.divider"),
            &["分割线", "divider", "fengexian", "fgx", "line"],
        ),
        (
            Link,
            crate::i18n::text("slash.link"),
            &["lianjie", "lj", "link", "url", "hyperlink"],
        ),
        (
            Image,
            crate::i18n::text("slash.image"),
            &["image", "tupian", "tp"],
        ),
        (
            Table,
            crate::i18n::text("slash.table"),
            &["table", "biaoge", "bg"],
        ),
    ];
    // The normal workbench has one accessible row per command. Retain Quiet's
    // group search terms and ordering without importing its icon grid.
    let mut hits = Vec::new();
    for &(kind, label, terms) in catalog {
        if q.is_empty() && empty && kind == Text {
            continue;
        }
        let common = matches!(kind, Link | Image | Table) || (kind == Todo && !q.is_empty());
        let group: &[&str] = if common {
            &["常用", "common", "changyong", "cy"]
        } else {
            &["基础", "basic", "jichu", "jc"]
        };
        let normalized = label.to_lowercase();
        let names = || std::iter::once(normalized.as_str()).chain(terms.iter().copied());
        let rank = if names().any(|t| t.starts_with(&q)) {
            0
        } else if group.iter().any(|t| t.starts_with(&q)) {
            1
        } else if names().any(|t| t.contains(&q)) {
            2
        } else if group.iter().any(|t| t.contains(&q)) {
            3
        } else {
            continue;
        };
        hits.push((rank, common, SlashItem { kind, label }));
    }
    hits.sort_by_key(|(rank, _, _)| *rank);
    let first_group = hits.first().is_some_and(|(_, group, _)| *group);
    hits.sort_by_key(|(_, group, _)| *group != first_group);
    hits.into_iter().map(|(_, _, item)| item).collect()
}
