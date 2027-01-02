//! Resource forms issue ordinary transactions; only verified AST-owned ranges
//! become Store edits. Reference resources update their shared definition.
use super::{Projection, message, parse_options};
use crate::rich_links::LinkTarget;
use markdown::mdast;
use nsh_base::rich_editor::{
    model::Node,
    state::{EditorState, EditorStateConfig, TextSelection, Transaction, TransactionOrigin},
};
use serde_json::json;
use std::{collections::HashMap, ops::Range};

const META: &str = "texzi.resource";

enum LinkSelection {
    BareUrl(Range<usize>),
    Text(Range<usize>),
}

#[cfg(test)]
thread_local! {
    static RESOURCE_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AUTHORED_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Link,
    Image,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceValues {
    pub url: String,
    pub title: Option<String>,
    pub alt: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceTarget {
    pub kind: ResourceKind,
    pub source: Range<usize>,
    pub values: ResourceValues,
    pub reference: Option<String>,
    reference_kind: Option<mdast::ReferenceKind>,
    pub visible: String,
    /// A new link owns this exact visible text selection, not an existing AST
    /// resource. Its source span is independently reconstructed by the guard.
    pub selection: Option<Range<usize>>,
}

pub(super) fn destination(value: &str) -> String {
    value.replace('&', "&amp;").replace('\\', "\\\\")
}
pub(super) fn title(value: &str) -> String {
    destination(value).replace('"', "\\\"")
}
fn label(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch == '&' {
            out.push_str("&amp;");
        } else {
            if ch.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}
fn key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
pub(super) fn definitions<'a>(
    node: &'a mdast::Node,
    out: &mut HashMap<String, &'a mdast::Definition>,
) {
    if let mdast::Node::Definition(definition) = node {
        out.entry(key(&definition.identifier)).or_insert(definition);
    }
    if let Some(children) = node.children() {
        for child in children {
            definitions(child, out);
        }
    }
}
fn target(
    node: &mdast::Node,
    defs: &HashMap<String, &mdast::Definition>,
) -> Option<ResourceTarget> {
    let p = node.position()?;
    let (kind, url, title, alt, reference) = match node {
        mdast::Node::Link(link) => (
            ResourceKind::Link,
            link.url.clone(),
            link.title.clone(),
            String::new(),
            None,
        ),
        mdast::Node::Image(image) => (
            ResourceKind::Image,
            image.url.clone(),
            image.title.clone(),
            image.alt.clone(),
            None,
        ),
        mdast::Node::LinkReference(link) => {
            let definition = defs.get(&key(&link.identifier))?;
            (
                ResourceKind::Link,
                definition.url.clone(),
                definition.title.clone(),
                String::new(),
                Some(link.identifier.clone()),
            )
        }
        mdast::Node::ImageReference(image) => {
            let definition = defs.get(&key(&image.identifier))?;
            (
                ResourceKind::Image,
                definition.url.clone(),
                definition.title.clone(),
                image.alt.clone(),
                Some(image.identifier.clone()),
            )
        }
        _ => return None,
    };
    let visible = match node {
        mdast::Node::Link(link) => link.children.iter().map(ToString::to_string).collect(),
        mdast::Node::LinkReference(link) => link.children.iter().map(ToString::to_string).collect(),
        _ => alt.clone(),
    };
    Some(ResourceTarget {
        kind,
        source: p.start.offset..p.end.offset,
        values: ResourceValues { url, title, alt },
        reference,
        reference_kind: match node {
            mdast::Node::LinkReference(r) => Some(r.reference_kind),
            _ => None,
        },
        visible,
        selection: None,
    })
}

fn link_destination(values: &ResourceValues) -> Result<String, String> {
    if values.url.is_empty()
        || values.url.contains(['\n', '\r', '<', '>'])
        || values
            .title
            .as_ref()
            .is_some_and(|v| v.contains(['\n', '\r']))
    {
        return Err("地址不能为空，地址和标题须为单行文字".into());
    }
    let suffix = values
        .title
        .as_ref()
        .map(|v| format!(" \"{}\"", title(v)))
        .unwrap_or_default();
    let destination = format!("<{}>{suffix}", destination(&values.url));
    let tree =
        markdown::to_mdast(&format!("[x]({destination})"), &parse_options()).map_err(message)?;
    let mut parsed = Vec::new();
    targets(&tree, &HashMap::new(), &mut parsed);
    if !parsed
        .first()
        .is_some_and(|t| t.values.url == values.url && t.values.title == values.title)
    {
        return Err("此地址或标题不能按当前 Markdown 语法保真写入".into());
    }
    Ok(destination)
}

pub(crate) fn new_image_source(values: &ResourceValues) -> Result<String, String> {
    if values.alt.contains(['\n', '\r']) {
        return Err("图片替代文字须是单行文字".into());
    }
    let to = link_destination(values)?;
    Ok(format!("![{}]({to})", label(&values.alt)))
}
fn format_node(node: &mdast::Node) -> bool {
    matches!(
        node,
        mdast::Node::Emphasis(_) | mdast::Node::Strong(_) | mdast::Node::Delete(_)
    )
}

// Source editing uses unmodified GFM. The resource hit index intentionally
// uses the importer's different treatment of bare URLs. Keep only byte ranges
// and resource records, so a property form need not retain a second full AST.
pub(super) struct AuthoredResources {
    targets: Vec<ResourceTarget>,
    definitions: HashMap<String, Option<Range<usize>>>,
    marks: Vec<AuthoredMark>,
}

struct AuthoredMark {
    outer: Option<Range<usize>>,
    first: Option<usize>,
    last: Option<usize>,
}

impl AuthoredResources {
    fn parse(source: &str) -> Result<Self, String> {
        #[cfg(test)]
        AUTHORED_PARSES.set(AUTHORED_PARSES.get() + 1);
        let tree = markdown::to_mdast(source, &parse_options()).map_err(message)?;
        let mut defs = HashMap::new();
        definitions(&tree, &mut defs);
        let mut all = Vec::new();
        targets(&tree, &defs, &mut all);
        let definitions = defs
            .into_iter()
            .map(|(name, def)| {
                (
                    name,
                    def.position.as_ref().map(|p| p.start.offset..p.end.offset),
                )
            })
            .collect();
        let mut marks = Vec::new();
        fn collect(node: &mdast::Node, marks: &mut Vec<AuthoredMark>) {
            if format_node(node) {
                let children = node.children().map(Vec::as_slice).unwrap_or_default();
                marks.push(AuthoredMark {
                    outer: node.position().map(|p| p.start.offset..p.end.offset),
                    first: children
                        .first()
                        .and_then(mdast::Node::position)
                        .map(|p| p.start.offset),
                    last: children
                        .last()
                        .and_then(mdast::Node::position)
                        .map(|p| p.end.offset),
                });
            }
            if let Some(children) = node.children() {
                for child in children {
                    collect(child, marks);
                }
            }
        }
        collect(&tree, &mut marks);
        Ok(Self {
            targets: all,
            definitions,
            marks,
        })
    }
}

// Preserve the original selected bytes, including escapes/entities and mark
// spelling. Fully selected emphasis delimiters belong inside the new link.
// A range that crosses only one edge of an emphasis splits that same spelling
// at the edge; complete tree equality below proves that no formatting moved.
fn link_edges(p: &Projection, range: &Range<usize>) -> Result<(String, String, String), String> {
    let (mut start, mut end) = (Vec::new(), Vec::new());
    for mark in &p.authored_resource_index()?.marks {
        let outer = mark.outer.as_ref().ok_or("格式范围缺少源码位置")?;
        let a = outer.start;
        let z = outer.end;
        let at_start = a < range.start && range.start < z;
        let at_end = a < range.end && range.end < z;
        if at_start != at_end {
            let first = mark.first.ok_or("格式起点不能映射")?;
            let last = mark.last.ok_or("格式终点不能映射")?;
            let open = p.source.get(a..first).ok_or("格式起点不能映射")?;
            let close = p.source.get(last..z).ok_or("格式终点不能映射")?;
            if open.is_empty()
                || close.is_empty()
                || !open
                    .bytes()
                    .chain(close.bytes())
                    .all(|b| matches!(b, b'*' | b'_' | b'~'))
            {
                return Err("此格式边界请在源码中插入链接".into());
            }
            if at_start {
                start.push((open, close));
            } else {
                end.push((open, close));
            }
        }
    }
    let prefix = format!(
        "{}[{}",
        start.iter().rev().map(|v| v.1).collect::<String>(),
        start.iter().map(|v| v.0).collect::<String>()
    );
    let suffix = format!("{}]", end.iter().rev().map(|v| v.1).collect::<String>());
    Ok((prefix, suffix, end.iter().map(|v| v.0).collect::<String>()))
}

fn creation_transaction(
    state: &EditorState,
    selection: &Range<usize>,
    values: &ResourceValues,
    text: &str,
) -> Result<Transaction, String> {
    let mut select = state.tr();
    select.set_selection(TextSelection::create(
        state.doc(),
        selection.start,
        Some(selection.end),
    ));
    let selected = state.apply(select).map_err(message)?;
    let ty = state.schema().mark_type("link").ok_or("链接格式尚未安装")?;
    let attrs = std::collections::BTreeMap::from([
        ("href".into(), json!(values.url)),
        ("title".into(), json!(values.title)),
    ]);
    let command = nsh_base::rich_editor::extensions::link::set_link(ty, attrs, vec![]);
    let mut made = None;
    if !command(&selected, Some(&mut |tr| made = Some(tr))) {
        return Err("此地址或文字上下文不能创建链接".into());
    }
    let mut tr = made.ok_or("链接命令没有生成事务")?;
    if selection.is_empty() {
        if text.is_empty() || text.contains(['\n', '\r']) {
            return Err("请输入单行链接文字".into());
        }
        tr.insert_text(text, None, None);
        tr.set_stored_marks(None);
    }
    Ok(tr)
}

fn creation_edits(
    p: &Projection,
    wanted: &ResourceTarget,
    values: &ResourceValues,
    text: &str,
) -> Result<Vec<(Range<usize>, String)>, String> {
    let selection = wanted.selection.as_ref().ok_or("新链接选区缺失")?;
    if p.new_link_target(selection.clone())? != *wanted {
        return Err("链接选区已变化，请重新打开".into());
    }
    let destination = link_destination(values)?;
    if selection.is_empty() {
        if text.is_empty() || text.contains(['\n', '\r']) {
            return Err("请输入单行链接文字".into());
        }
        return Ok(vec![(
            wanted.source.clone(),
            format!("[{}]({destination})", label(text)),
        )]);
    }
    if text != wanted.visible {
        return Err("选中文字保持原样；修改文字请先返回正文".into());
    }
    let (prefix, close, reopen) = link_edges(p, &wanted.source)?;
    Ok(vec![
        (wanted.source.start..wanted.source.start, prefix),
        (
            wanted.source.end..wanted.source.end,
            format!("{close}({destination}){reopen}"),
        ),
    ])
}
pub(super) fn targets(
    node: &mdast::Node,
    defs: &HashMap<String, &mdast::Definition>,
    out: &mut Vec<ResourceTarget>,
) {
    if let Some(target) = target(node, defs) {
        out.push(target);
    }
    if let Some(children) = node.children() {
        for child in children {
            targets(child, defs, out);
        }
    }
}

fn bracket_end(raw: &str, start: usize) -> Option<usize> {
    let mut escaped = false;
    let mut depth = 1;
    for (at, ch) in raw[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '[' {
            depth += 1;
        }
        if ch == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(start + at);
            }
        }
    }
    None
}
fn smallest(range: Range<usize>, old: &str, new: String) -> Option<(Range<usize>, String)> {
    if old == new {
        return None;
    }
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, z)| a == z)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, z)| a == z)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    Some((
        range.start + prefix..range.end - suffix,
        new[prefix..new.len() - suffix].to_owned(),
    ))
}
// The destination belongs to the author, even when a different spelling
// would import with the same URL and title. Check the actual replacement
// rather than a newly serialized destination. Only a shorthand reference
// needs a new suffix: its original label is also its definition key.
fn image_alt_edit(
    source: &str,
    index: &AuthoredResources,
    image: &ResourceTarget,
    values: &ResourceValues,
) -> Result<Vec<super::SourceEdit>, String> {
    const INVALID: &str = "图片替代文字不能保真映射，原文未变";
    let raw = &source[image.source.clone()];
    let end = bracket_end(raw, 2).ok_or(INVALID)?;
    let suffix = match (&image.reference, &raw[end + 1..]) {
        (None, tail) if tail.starts_with('(') => tail,
        (Some(_), "" | "[]") => &raw[1..=end],
        (Some(_), tail) if tail.starts_with('[') => tail,
        _ => return Err(INVALID.into()),
    };
    let replacement = format!("![{}]{suffix}", label(&values.alt));
    let mut probe = replacement.clone();
    if let Some(id) = &image.reference {
        let span = index
            .definitions
            .get(&key(id))
            .and_then(Option::as_ref)
            .ok_or(INVALID)?;
        probe.push_str("\n\n");
        probe.push_str(&source[span.clone()]);
    }
    let checked = AuthoredResources::parse(&probe)?;
    if !checked.targets.iter().any(|t| {
        t.kind == ResourceKind::Image
            && t.source == (0..replacement.len())
            && t.reference == image.reference
            && t.values == *values
    }) {
        return Err(INVALID.into());
    }
    Ok(smallest(image.source.clone(), raw, replacement)
        .into_iter()
        .collect())
}

fn edits(
    p: &Projection,
    wanted: &ResourceTarget,
    values: &ResourceValues,
) -> Result<Vec<(Range<usize>, String)>, String> {
    if values.url.is_empty()
        || values.url.contains(['\n', '\r', '<', '>'])
        || values
            .title
            .as_ref()
            .is_some_and(|t| t.contains(['\n', '\r']))
        || values.alt.contains(['\n', '\r'])
    {
        return Err("地址不能为空，地址和属性须为单行文字".into());
    }
    let index = p.authored_resource_index()?;
    let actual = index
        .targets
        .iter()
        .find(|a| a.source == wanted.source && a.kind == wanted.kind)
        .ok_or("该链接或图片已变化，请重新打开属性")?;
    if actual != wanted {
        return Err("该链接或图片已变化，请重新打开属性".into());
    }
    if actual.values == *values {
        return Ok(vec![]);
    }
    if actual.kind == ResourceKind::Image
        && actual.values.url == values.url
        && actual.values.title == values.title
    {
        return image_alt_edit(&p.source, index, actual, values);
    }
    let suffix = values
        .title
        .as_ref()
        .map(|v| format!(" \"{}\"", title(v)))
        .unwrap_or_default();
    let destination = format!("<{}>{suffix}", destination(&values.url));
    // Check that Markdown reads exactly what the form requested, before any
    // transaction is published (no silent URL/entity coercion).
    let check =
        markdown::to_mdast(&format!("[x]({destination})"), &parse_options()).map_err(message)?;
    let mut parsed = Vec::new();
    targets(&check, &HashMap::new(), &mut parsed);
    if !parsed
        .first()
        .is_some_and(|t| t.values.url == values.url && t.values.title == values.title)
    {
        return Err("此地址或标题不能按当前 Markdown 语法保真写入".into());
    }
    let raw = &p.source[actual.source.clone()];
    let mut changes = Vec::new();
    if let Some(id) = &actual.reference {
        if actual.values.url != values.url || actual.values.title != values.title {
            let span = index.definitions.get(&key(id)).ok_or("引用定义已不存在")?;
            let span = span.clone().ok_or("引用定义缺少源范围")?;
            let original = &p.source[span.clone()];
            let end = bracket_end(original, 1).ok_or("引用定义前缀不能映射")?;
            if original.as_bytes().get(end + 1) != Some(&b':') {
                return Err("引用定义前缀不能映射".into());
            }
            let prefix = end
                + 2
                + original[end + 2..]
                    .bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
            if let Some(edit) = smallest(
                span,
                original,
                format!("{}{destination}", &original[..prefix]),
            ) {
                changes.push(edit);
            }
        }
        if actual.kind == ResourceKind::Image && actual.values.alt != values.alt {
            let replacement = format!("![{}][{id}]", label(&values.alt));
            if let Some(edit) = smallest(actual.source.clone(), raw, replacement) {
                changes.push(edit);
            }
        }
    } else {
        let replacement = if actual.kind == ResourceKind::Image {
            let alt = if actual.values.alt == values.alt {
                let end = bracket_end(raw, 2).ok_or("图片文字不能映射")?;
                raw[2..end].to_owned()
            } else {
                label(&values.alt)
            };
            format!("![{alt}]({destination})")
        } else {
            let text = if raw.starts_with('[') {
                let end = bracket_end(raw, 1).ok_or("链接文字不能映射")?;
                raw[1..end].to_owned()
            } else {
                label(&actual.visible)
            };
            format!("[{text}]({destination})")
        };
        if let Some(edit) = smallest(actual.source.clone(), raw, replacement) {
            changes.push(edit);
        }
    }
    changes.sort_by_key(|(range, _)| range.start);
    Ok(changes)
}

impl Projection {
    fn authored_resource_index(&self) -> Result<&AuthoredResources, String> {
        self.authored_resources
            .get_or_init(|| AuthoredResources::parse(&self.source))
            .as_ref()
            .map_err(Clone::clone)
    }

    #[cfg(test)]
    pub(crate) fn link_parse_counts() -> (usize, usize) {
        (RESOURCE_PARSES.get(), AUTHORED_PARSES.get())
    }

    fn new_link_source_range(
        &self,
        selection: &Range<usize>,
    ) -> Result<(&super::Block, usize, Range<usize>), String> {
        if selection.start > selection.end || selection.end > self.doc.content().size() {
            return Err("链接选区范围无效".into());
        }
        let a = self.doc.resolve(selection.start).map_err(message)?;
        let z = self.doc.resolve(selection.end).map_err(message)?;
        if !a.same_parent(&z) || !a.parent().is_textblock() || a.parent().ty().name() == "codeBlock"
        {
            return Err("请在同一正文段、标题或单元格内选择链接文字".into());
        }
        let ty = self
            .doc
            .ty()
            .schema()
            .mark_type("link")
            .ok_or("链接格式尚未安装")?;
        if !a.parent().ty().allows_mark_type(&ty) {
            return Err("当前文字块不支持链接".into());
        }
        let mut base = 0;
        let mut found = None;
        for block in &self.blocks {
            let end = base + block.node.node_size();
            if selection.start > base && selection.end < end {
                if block.opaque {
                    return Err("原样块请使用该块的“编辑源码”".into());
                }
                found = Some((block, base));
                break;
            }
            base = end;
        }
        let (block, base) = found.ok_or("链接选区不能映射到正文块")?;
        let mut plain = true;
        if selection.is_empty() {
            plain = !a
                .marks()
                .iter()
                .any(|m| matches!(m.ty.name(), "link" | "code"));
        } else {
            self.doc
                .nodes_between(selection.start, selection.end, &mut |node, _, _, _| {
                    if node.is_text() {
                        plain &= !node
                            .marks()
                            .iter()
                            .any(|m| matches!(m.ty.name(), "link" | "code"));
                    } else if node.is_leaf() {
                        plain = false;
                    }
                    true
                });
        }
        if !plain {
            return Err("请只选择普通或强调文字；已有链接、行内代码和图片请分别编辑".into());
        }
        let source = if selection.is_empty() {
            let at = self
                .source_position(selection.start)
                .ok_or("此光标位置不能保真插入链接，请选择文字后重试")?;
            at..at
        } else {
            let mut at = selection.start;
            let mut range = None::<Range<usize>>;
            for unit in &block.text_map.units {
                let rich = base + unit.rich.start..base + unit.rich.end;
                if rich.start < selection.end && rich.end > selection.start {
                    if rich.start != at || rich.end > selection.end {
                        return Err("链接选区不能拆分转义、实体或Unicode字符".into());
                    }
                    at = rich.end;
                    match &mut range {
                        Some(range) => range.end = unit.source.end,
                        None => range = Some(unit.source.clone()),
                    }
                }
            }
            if at != selection.end {
                return Err("链接选区的文字范围不能保真映射".into());
            }
            range.ok_or("请先选择链接文字")?
        };
        Ok((block, base, source))
    }

    fn new_link_target(&self, selection: Range<usize>) -> Result<ResourceTarget, String> {
        let (block, base, mut source) = self.new_link_source_range(&selection)?;
        if !selection.is_empty() {
            for outer in self
                .authored_resource_index()?
                .marks
                .iter()
                .filter_map(|m| m.outer.as_ref())
            {
                if outer.end <= block.source.start || outer.start >= block.source.end {
                    continue;
                }
                let mut owned = block
                    .text_map
                    .units
                    .iter()
                    .filter(|unit| unit.source.start >= outer.start && unit.source.end <= outer.end)
                    .peekable();
                if owned.peek().is_some()
                    && owned.all(|unit| {
                        base + unit.rich.start >= selection.start
                            && base + unit.rich.end <= selection.end
                    })
                {
                    source.start = source.start.min(outer.start);
                    source.end = source.end.max(outer.end);
                }
            }
        }
        Ok(ResourceTarget {
            kind: ResourceKind::Link,
            source,
            values: ResourceValues {
                url: String::new(),
                title: None,
                alt: String::new(),
            },
            reference: None,
            reference_kind: None,
            visible: self
                .doc
                .text_between(selection.start, selection.end, None, None),
            selection: Some(selection),
        })
    }

    fn link_selection(&self, state: &EditorState) -> Result<LinkSelection, String> {
        if state.doc() != &self.doc || state.selection().as_text().is_none() {
            return Err("链接需要当前正文中的文字选区".into());
        }
        let selection = state.selection();
        if selection.empty()
            && let Some(link) = crate::rich_links::selection_target(state)
            && link.label.is_none()
        {
            return Ok(LinkSelection::BareUrl(link.range));
        }
        // Quiet's URL form uses only the first selected block's suffix for
        // a multi-block range, including a backwards selection.
        let first = selection.resolved_from();
        let end = selection.to().min(first.end(first.depth));
        Ok(LinkSelection::Text(selection.from()..end))
    }

    /// A ready creation range suffices for the button: an existing resource
    /// could change which form opens, but could only return success here.
    /// Our non-MDX parser cannot fail on Markdown. Widening owns delimiters
    /// for the form and the edit, and never rejects a validated range.
    pub(crate) fn link_available(&self, state: &EditorState) -> Result<(), String> {
        match self.link_selection(state)? {
            LinkSelection::BareUrl(url) => self.new_link_source_range(&url).map(|_| ()),
            LinkSelection::Text(range) if self.new_link_source_range(&range).is_ok() => Ok(()),
            // A link label may still be editable. Preserve the full diagnostic
            // when neither editing nor creating a link is possible.
            LinkSelection::Text(_) => self.link_target(state).map(|_| ()),
        }
    }

    /// The same form edits an existing link or creates one over the exact
    /// selected text. A selection crossing an existing link never edits just
    /// whichever endpoint happens to have a link mark.
    pub fn link_target(&self, state: &EditorState) -> Result<ResourceTarget, String> {
        let range = match self.link_selection(state)? {
            LinkSelection::BareUrl(url) => return self.new_link_target(url),
            LinkSelection::Text(range) => range,
        };
        let selection = state.selection();
        if let Ok(target) = self
            .resource_at(selection.head(), ResourceKind::Link)
            .or_else(|_| self.resource_at(selection.from(), ResourceKind::Link))
        {
            let a = self.source_position(selection.from());
            let z = self.source_position(selection.to());
            if selection.empty()
                || a.zip(z)
                    .is_some_and(|(a, z)| a >= target.source.start && z <= target.source.end)
            {
                return Ok(target);
            }
        }
        self.new_link_target(range)
    }
    pub fn insert_link_transaction(
        &self,
        state: &EditorState,
        target: &ResourceTarget,
        values: &ResourceValues,
        text: &str,
    ) -> Result<Transaction, String> {
        if state.doc() != &self.doc {
            return Err("属性面板版本已过期，请重新打开".into());
        }
        let changes = creation_edits(self, target, values, text)?;
        let selection = target.selection.as_ref().ok_or("新链接选区缺失")?;
        let mut tr = creation_transaction(state, selection, values, text)?;
        let mut raw = self.source.clone();
        for (range, text) in changes.iter().rev() {
            raw.replace_range(range.clone(), text);
        }
        if Self::parse_live(tr.doc(), raw)?.doc != *tr.doc() {
            return Err("此格式边界不能保真插入链接，请调整选区或使用源码".into());
        }
        tr.set_origin(TransactionOrigin::User);
        tr.set_meta(META,json!({"kind":"insertLink","from":target.source.start,"to":target.source.end,"richFrom":selection.start,"richTo":selection.end,"url":values.url,"title":values.title,"alt":"","text":text}));
        Ok(tr)
    }
    pub(super) fn resource_entries(&self) -> Result<&[ResourceTarget], String> {
        // The source is immutable within a projection. Multiple link hints
        // and property lookups share a single parse of its resource spans.
        self.resources
            .get_or_init(|| {
                #[cfg(test)]
                RESOURCE_PARSES.set(RESOURCE_PARSES.get() + 1);
                let tree = super::import_format()
                    .parse_mdast(&self.source, &parse_options())
                    .map_err(message)?;
                let mut defs = HashMap::new();
                definitions(&tree, &mut defs);
                let mut all = Vec::new();
                targets(&tree, &defs, &mut all);
                Ok(all)
            })
            .as_ref()
            .map(Vec::as_slice)
            .map_err(Clone::clone)
    }

    #[cfg(test)]
    pub(super) fn uncounted_resource_entries(&self) -> &[ResourceTarget] {
        let count = RESOURCE_PARSES.get();
        let entries = self.resource_entries().unwrap();
        RESOURCE_PARSES.set(count);
        entries
    }

    /// A shortcut reference shares its label with the identifier, and
    /// an angle link with the destination. Once either label changes, a
    /// literal splice can silently rebind it (even to another definition
    /// with the same URL). Expand only that AST resource, before the
    /// generic text rewrite or the paragraph serializer can run.
    pub(super) fn shared_link_label_edit(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Option<Result<(super::SourceEdit, Projection), String>> {
        use nsh_base::rich_editor::transform::{AddMarkStep, ReplaceStep};
        let [tr] = applied else {
            return None;
        };
        let (replace, tail) = tr.steps.split_first()?;
        let step = replace.as_any().downcast_ref::<ReplaceStep>()?;
        if step.structure || step.slice.open_start != 0 || step.slice.open_end != 0 {
            return None;
        }
        let inserted = match step.slice.content.children() {
            [] if tail.is_empty() && step.from < step.to => "",
            [leaf] if tail.is_empty() && leaf.marks().iter().any(|m| m.ty.name() == "link") => {
                leaf.text()?
            }
            // At a label's non-inclusive end, inherit_replacement_link
            // contributes exactly one mark spanning the typed text.
            [leaf]
                if leaf.marks().is_empty()
                    && step.from < step.to
                    && tr.origin() == Some(&TransactionOrigin::Input) =>
            {
                let [add] = tail else {
                    return None;
                };
                let mark = add.as_any().downcast_ref::<AddMarkStep>()?;
                if mark.mark.ty.name() != "link"
                    || mark.from != step.from
                    || mark.to != step.from + step.slice.size()
                {
                    return None;
                }
                leaf.text()?
            }
            _ => return None,
        };
        let (from, to) = (step.from, step.to);
        let pos = self.doc.resolve(from).ok()?;
        if pos.depth == 0 || !pos.same_parent(&self.doc.resolve(to).ok()?) {
            return None;
        }
        let leaf = pos.parent().maybe_child(pos.index(pos.depth))?;
        if !leaf.is_text()
            || !leaf.marks().iter().any(|m| m.ty.name() == "link")
            || tr.docs.first() != Some(&self.doc)
        {
            return None;
        }
        let block = self.blocks.get(pos.index(0))?;
        if block.opaque {
            return None;
        }
        let base = pos.before(1);
        let first = block.text_map.unit_at(from - base)?;
        let link = self
            .resource_entries()
            .ok()?
            .iter()
            .find(|t| t.kind == ResourceKind::Link && t.source.contains(&first.source.start))?;
        let raw = self.source.get(link.source.clone())?;
        let (body, suffix) = match link.reference_kind {
            Some(mdast::ReferenceKind::Shortcut | mdast::ReferenceKind::Collapsed) => {
                let id = if link.reference_kind == Some(mdast::ReferenceKind::Collapsed) {
                    raw.strip_suffix("[]")?
                } else {
                    raw
                };
                (id.strip_prefix('[')?.strip_suffix(']')?, id.to_owned())
            }
            None if link.reference.is_none() && link.values.title.is_none() => {
                let url = raw.strip_prefix('<')?.strip_suffix('>')?;
                let target = &link.values.url;
                let http = url.split_once("://").is_some_and(|(scheme, _)| {
                    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
                });
                if link.visible != url
                    || !(http && target == url || target.strip_prefix("mailto:") == Some(url))
                {
                    return None;
                }
                (url, format!("(<{target}>)"))
            }
            _ => return None,
        };
        let span = block.text_map.rich_span_of_source(&link.source)?;
        if from < base + span.start || to > base + span.end {
            return None;
        }
        let start = link.source.start + 1;
        let endpoint = |at| {
            let mapped = block.text_map.source_positions(at - base);
            let mut owned = mapped
                .into_iter()
                .filter(|&i| (start..=start + body.len()).contains(&i));
            let byte = owned.next()?;
            owned.next().is_none().then_some(byte - start)
        };
        let verify = || {
            let (a, z) = (endpoint(from)?, endpoint(to)?);
            if a > z || inserted.contains(['\n', '\r']) {
                return None;
            }
            let left = body.get(..a)?;
            let right = body.get(z..)?;
            for escaped in [false, true] {
                let text = if escaped {
                    label(inserted)
                } else {
                    inserted.to_owned()
                };
                if escaped && text == inserted {
                    break;
                }
                let replacement = if left.is_empty() && right.is_empty() && text.is_empty() {
                    String::new()
                } else {
                    format!("[{left}{text}{right}]{suffix}")
                };
                let mut source = self.source.clone();
                source.replace_range(link.source.clone(), &replacement);
                if let Ok(projected) = Projection::parse_live(next, source)
                    && &projected.doc == next
                {
                    if !replacement.is_empty() && link.reference.is_some() {
                        // Equal hrefs are not proof of the same definition.
                        let spelling = link.source.start..link.source.start + replacement.len();
                        if !projected.resource_entries().ok()?.iter().any(|candidate| {
                            candidate.kind == ResourceKind::Link
                                && candidate.source == spelling
                                && candidate.reference == link.reference
                        }) {
                            continue;
                        }
                    }
                    return Some(((link.source.clone(), replacement), projected));
                }
            }
            None
        };
        Some(
            verify().ok_or_else(|| "无法保留链接原目标和相邻内容，请在源码中编辑；原文未变".into()),
        )
    }

    pub fn resource_at(&self, rich: usize, kind: ResourceKind) -> Result<ResourceTarget, String> {
        let byte = self
            .source_position(rich)
            .ok_or("请先把光标放入链接文字或选择图片")?;
        self.resource_entries()?
            .iter()
            .filter(|t| t.kind == kind && byte >= t.source.start && byte <= t.source.end)
            .min_by_key(|t| t.source.len())
            .cloned()
            .ok_or_else(|| "请先把光标放入链接文字或选择图片".into())
    }

    /// A rendered link mark may cover adjacent AST links with equal attrs.
    /// Bound it again using the hit character's owned source and that link's
    /// actual visible units, without making an edit or normalizing its source.
    pub(crate) fn link_from_source(
        &self,
        doc: &Node,
        pos: usize,
        mut marked: LinkTarget,
    ) -> Option<LinkTarget> {
        let at = doc.resolve(pos).ok()?;
        let block = self.blocks.get(at.index(0))?;
        if at.depth == 0 || block.opaque || &block.node != at.node(1) {
            return None;
        }
        let base = at.before(1);
        let unit = block.text_map.unit_at(pos - base)?;
        let own = self.block_links(block);
        let (start, resources) = match &own {
            Some((start, links)) => (*start, &links.targets[..]),
            None => (0, self.resource_entries().ok()?),
        };
        let first = resources
            .partition_point(|resource| start + resource.source.start < block.source.start);
        let source = resources[first..]
            .iter()
            .take_while(|resource| start + resource.source.start <= unit.source.start)
            .filter(|resource| {
                resource.kind == ResourceKind::Link
                    && start + resource.source.end >= unit.source.end
                    && start + resource.source.end <= block.source.end
                    && resource.values.url == marked.href
            })
            .min_by_key(|resource| resource.source.len())
            .map(|resource| start + resource.source.start..start + resource.source.end)?;
        let visible = block.text_map.rich_span_of_source(&source)?;
        let range = base + visible.start..base + visible.end;
        if !range.contains(&pos) || range.start < marked.range.start || range.end > marked.range.end
        {
            return None;
        }
        let raw = self.source.get(source)?;
        marked.missing_protocol = raw
            .as_bytes()
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case(b"www."));
        marked.label = Some(doc.text_between(range.start, range.end, Some(" "), None));
        marked.range = range;
        Some(marked)
    }
    pub fn resource_transaction(
        &self,
        state: &EditorState,
        target: &ResourceTarget,
        values: &ResourceValues,
    ) -> Result<Transaction, String> {
        if state.doc() != &self.doc {
            return Err("属性面板版本已过期，请重新打开".into());
        }
        let changes = edits(self, target, values)?;
        let mut raw = self.source.clone();
        for (range, text) in changes.iter().rev() {
            raw.replace_range(range.clone(), text);
        }
        let projected = self.reparse_edits(raw, &changes)?;
        let mut tr = state.tr();
        if !changes.is_empty() {
            tr.replace_with(
                0,
                state.doc().content().size(),
                projected.doc.content().clone(),
            )
            .map_err(message)?;
            let old_byte = self
                .source_position(state.selection().head())
                .unwrap_or(target.source.start);
            let mut byte = old_byte;
            let mut shift: isize = 0;
            for (range, text) in &changes {
                if range.end <= old_byte {
                    shift += text.len() as isize - range.len() as isize;
                    byte = old_byte.saturating_add_signed(shift);
                } else if range.start <= old_byte {
                    byte = range.start.saturating_add_signed(shift) + text.len();
                    break;
                }
            }
            let pos = projected
                .nearest_rich_position(byte)
                .ok_or("修改后的正文位置不能映射")?;
            tr.set_selection(TextSelection::create(&projected.doc, pos, None));
            tr.set_origin(TransactionOrigin::User);
            tr.set_meta(META, json!({"kind": if target.kind == ResourceKind::Link {"link"} else {"image"}, "from":target.source.start,"to":target.source.end,"url":values.url,"title":values.title,"alt":values.alt}));
        }
        Ok(tr)
    }
}

pub(super) fn transaction_edits(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<Vec<(Range<usize>, String)>>, String> {
    let Some(meta) = applied.iter().find_map(|tr| tr.get_meta(META)) else {
        return Ok(None);
    };
    if applied
        .iter()
        .filter(|tr| tr.get_meta(META).is_some())
        .count()
        != 1
    {
        return Err("资源操作包含多个属性提交，原文未变".into());
    }
    if meta["kind"].as_str() == Some("insertLink") {
        let position = |key: &str| {
            meta[key]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or("新链接范围无效")
        };
        let selection = position("richFrom")?..position("richTo")?;
        let target = p.new_link_target(selection.clone())?;
        if target.source != (position("from")?..position("to")?) {
            return Err("新链接源码范围与真实选区不一致".into());
        }
        let values = ResourceValues {
            url: meta["url"].as_str().ok_or("链接地址无效")?.into(),
            title: if meta["title"].is_null() {
                None
            } else {
                Some(meta["title"].as_str().ok_or("链接标题无效")?.into())
            },
            alt: String::new(),
        };
        let text = meta["text"].as_str().ok_or("链接文字无效")?;
        let changes = creation_edits(p, &target, &values, text)?;
        let state = EditorState::create(
            EditorStateConfig::new(p.doc.ty().schema().clone()).doc(p.doc.clone()),
        )
        .map_err(message)?;
        let expected = creation_transaction(&state, &selection, &values, text)?;
        if expected.doc() != next {
            return Err("新链接操作包含非目标文字改动，原文未变".into());
        }
        let mut raw = p.source.clone();
        for (range, text) in changes.iter().rev() {
            raw.replace_range(range.clone(), text);
        }
        if Projection::parse_live(next, raw)?.doc != *next {
            return Err("新链接操作不能保真往返，原文未变".into());
        }
        return Ok(Some(changes));
    }
    let kind = match meta["kind"].as_str() {
        Some("link") => ResourceKind::Link,
        Some("image") => ResourceKind::Image,
        _ => return Err("资源操作类型无效".into()),
    };
    let from = meta["from"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or("资源源范围无效")?;
    let to = meta["to"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or("资源源范围无效")?;
    let target = p
        .authored_resource_index()?
        .targets
        .iter()
        .find(|t| t.kind == kind && t.source == (from..to))
        .ok_or("资源源范围已变化")?;
    let values = ResourceValues {
        url: meta["url"].as_str().ok_or("资源地址无效")?.into(),
        title: if meta["title"].is_null() {
            None
        } else {
            Some(meta["title"].as_str().ok_or("资源标题无效")?.into())
        },
        alt: meta["alt"].as_str().ok_or("图片替代文本无效")?.into(),
    };
    let changes = edits(p, target, &values)?;
    let mut raw = p.source.clone();
    for (range, text) in changes.iter().rev() {
        raw.replace_range(range.clone(), text);
    }
    if Projection::parse_live(next, raw)?.doc != *next {
        return Err("资源操作不能保真往返，原文未变".into());
    }
    Ok(Some(changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};

    fn selected(raw: &str, anchor: usize, head: usize) -> (Projection, EditorState) {
        let manager = super::super::manager();
        let p = Projection::parse(manager.schema(), raw.into()).unwrap();
        let state = EditorState::create(
            EditorStateConfig::new(manager.schema().clone())
                .doc(p.doc.clone())
                .selection(TextSelection::create(&p.doc, anchor, Some(head))),
        )
        .unwrap();
        (p, state)
    }

    #[test]
    fn link_readiness_leaves_author_bytes_for_the_actual_form() {
        for (raw, a, h, spelling) in [
            ("甲\\* &amp; 🚀 tail", 1, 8, "甲\\* &amp; 🚀"),
            ("__bold__ + ~~gone~~", 12, 1, "__bold__ + ~~gone~~"),
            ("**RECOVERY87ACTIVE**", 1, 17, "**RECOVERY87ACTIVE**"),
            ("head\n\ntail", 9, 2, "ead"),
            ("https://example.org tail", 4, 4, "https://example.org"),
        ] {
            let (p, state) = selected(raw, a, h);
            let counts = Projection::link_parse_counts();
            p.link_available(&state).unwrap();
            assert!(p.resources.get().is_none());
            assert_eq!(Projection::link_parse_counts(), counts);
            let target = p.link_target(&state).unwrap();
            assert!(target.selection.is_some());
            assert_eq!(&raw[target.source], spelling, "{raw}");
        }
    }

    #[test]
    fn link_readiness_preserves_existing_resources_and_exact_refusals() {
        for (raw, a, h, reference) in [
            ("[one](./old) tail", 1, 4, None),
            ("left[one](./old)right", 8, 8, None),
            (
                "[one][shared] tail\n\n[shared]: ./old\n",
                1,
                4,
                Some("shared"),
            ),
        ] {
            let (p, state) = selected(raw, a, h);
            let counts = Projection::link_parse_counts();
            p.link_available(&state).unwrap();
            let target = p.link_target(&state).unwrap();
            assert!(target.selection.is_none());
            assert_eq!(target.reference.as_deref(), reference);
            assert_eq!(target.values.url, "./old");
            assert_eq!(Projection::link_parse_counts(), (counts.0 + 1, counts.1));
        }
        for (raw, head) in [
            ("plain [label](./old)", 12),
            ("`code` text", 10),
            ("<custom>保留</custom>\n", 2),
        ] {
            let (p, state) = selected(raw, 1, head);
            let full = p.link_target(&state).unwrap_err();
            assert_eq!(p.link_available(&state), Err(full), "{raw}");
        }
    }

    #[test]
    fn link_creation_guard_binds_real_text_range_and_refuses_metadata_plus_an_unrelated_edit() {
        let manager = super::super::manager();
        let p =
            Projection::parse(manager.schema(), "plain\n\n<custom>stay</custom>\n".into()).unwrap();
        let state = EditorState::create(
            EditorStateConfig::new(manager.schema().clone())
                .doc(p.doc.clone())
                .selection(TextSelection::create(&p.doc, 1, Some(6))),
        )
        .unwrap();
        let target = p.link_target(&state).unwrap();
        let values = ResourceValues {
            url: "./new".into(),
            title: None,
            alt: String::new(),
        };
        let tr = p
            .insert_link_transaction(&state, &target, &values, "plain")
            .unwrap();
        let meta = tr.get_meta(META).unwrap().clone();
        let requested = tr.doc().clone();
        let (next, applied) = state.apply_transaction(tr).unwrap();
        assert!(
            p.verified_resource_transaction(next.doc(), &applied)
                .unwrap()
        );
        let mut forged = state.tr();
        forged
            .replace_with(0, state.doc().content().size(), requested.content().clone())
            .unwrap();
        let at = forged.doc().content().size() - 2;
        forged.insert_text("X", Some(at), Some(at));
        forged.set_meta(META, meta.clone());
        let (next, applied) = state.apply_transaction(forged).unwrap();
        assert!(
            p.verified_resource_transaction(next.doc(), &applied)
                .is_err()
        );
        let mut wrong_range = state.tr();
        wrong_range
            .replace_with(0, state.doc().content().size(), requested.content().clone())
            .unwrap();
        let mut altered = meta;
        altered["from"] = json!(1);
        wrong_range.set_meta(META, altered);
        let (next, applied) = state.apply_transaction(wrong_range).unwrap();
        assert!(
            p.verified_resource_transaction(next.doc(), &applied)
                .is_err()
        );
    }
    #[test]
    fn resource_guard_requires_real_ast_target_and_the_complete_requested_tree() {
        let manager = super::super::manager();
        let p = Projection::parse(
            manager.schema(),
            "[label](./old)\n\n<custom>stay</custom>".into(),
        )
        .unwrap();
        let state = EditorState::create(
            EditorStateConfig::new(manager.schema().clone()).doc(p.doc.clone()),
        )
        .unwrap();
        let target = p.resource_at(2, ResourceKind::Link).unwrap();
        let mut values = target.values.clone();
        values.url = "./new".into();
        let tr = p.resource_transaction(&state, &target, &values).unwrap();
        let (next, applied) = state.apply_transaction(tr).unwrap();
        assert!(
            p.verified_resource_transaction(next.doc(), &applied)
                .unwrap()
        );
        let mut unrelated = state.tr();
        unrelated.insert_text("X", Some(2), Some(2));
        unrelated.set_meta(META, json!({"kind":"link","from":target.source.start,"to":target.source.end,"url":"./new","title":null,"alt":""}));
        let (next, applied) = state.apply_transaction(unrelated).unwrap();
        assert!(
            p.verified_resource_transaction(next.doc(), &applied)
                .is_err()
        );
        let mut ordinary = state.tr();
        ordinary.insert_text("X", Some(2), Some(2));
        let (next, applied) = state.apply_transaction(ordinary).unwrap();
        assert!(
            !p.verified_resource_transaction(next.doc(), &applied)
                .unwrap()
        );
    }

    #[test]
    fn inferred_reference_edits_keep_the_definition_even_when_a_new_id_has_the_same_href() {
        let tail = " [peer][fold] [other][foqld]\n\n[fold]: ./same 'Keep'\n[foqld]: ./same 'Keep'\n\n__Tail__\n";
        let expected = format!("[FoqLd][FoLd]{tail}");
        for suffix in ["", "[]"] {
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(
                    &json!({
                        "id":"implicit-same-href","source":format!("[Fo|Ld]{suffix}{tail}"),
                        "bom":true,"requiresEdit":true,"final":expected,
                        "steps":[{"text":"q","save":true,"ownUndo":true}]
                    }),
                    eol,
                );
            }
        }
        // Changing only the first shared definition through the resource form
        // must still update the edited link and peer, but not the third link.
        let (p, state) = selected(&expected, 2, 2);
        let target = p.link_target(&state).unwrap();
        assert_eq!(target.reference.as_deref(), Some("fold"));
        let mut values = target.values.clone();
        values.url = "./after.md".into();
        let tr = p.resource_transaction(&state, &target, &values).unwrap();
        let (after, applied) = state.apply_transaction(tr).unwrap();
        let mut disk = expected.clone();
        for (range, text) in transaction_edits(&p, after.doc(), &applied)
            .unwrap()
            .unwrap()
            .into_iter()
            .rev()
        {
            disk.replace_range(range, &text);
        }
        assert_eq!(
            disk,
            expected.replacen("./same 'Keep'", "<./after.md> \"Keep\"", 1)
        );
        let fresh = Projection::parse(after.schema(), disk).unwrap();
        assert_eq!(&fresh.doc, after.doc());
        let links = fresh.resource_entries().unwrap();
        let urls: Vec<_> = links.iter().map(|link| link.values.url.as_str()).collect();
        assert_eq!(urls, ["./after.md", "./after.md", "./same"]);
    }

    #[test]
    fn resource_form_and_transaction_reuse_authored_ranges_without_importing_bare_urls() {
        let raw =
            "[label][keep] then https://example.org\n\n[keep]: ./old 'verbatim'\n\n__neighbour__";
        let (p, state) = selected(raw, 2, 2);
        let before = Projection::link_parse_counts();
        let target = p.link_target(&state).unwrap();
        assert_eq!(target.reference.as_deref(), Some("keep"));
        assert_eq!(p.resource_entries().unwrap().len(), 1);
        let mut values = target.values.clone();
        values.url = "./new".into();
        let tr = p.resource_transaction(&state, &target, &values).unwrap();
        let (after, applied) = state.apply_transaction(tr).unwrap();
        let edits = transaction_edits(&p, after.doc(), &applied)
            .unwrap()
            .unwrap();
        let mut saved = raw.to_owned();
        for (range, text) in edits.into_iter().rev() {
            saved.replace_range(range, &text);
        }
        assert_eq!(
            saved,
            raw.replace("./old 'verbatim'", "<./new> \"verbatim\"")
        );
        // Raw GFM recognizes the bare URL; the actual rendered resource hit
        // list intentionally did not. Rechecking either must not parse again.
        assert_eq!(p.authored_resource_index().unwrap().targets.len(), 2);
        assert_eq!(p.resource_entries().unwrap().len(), 1);
        assert_eq!(
            Projection::link_parse_counts(),
            (before.0 + 1, before.1 + 1)
        );
    }
}
