//! Standalone Obsidian picture references in a named Markdown file. The Store
//! retains the entire original token. Resolution is local to the document.
use super::text_map::{TextMap, Unit};
use markdown::mdast;
use nsh_base::rich_editor::{
    extensions::{Extension, GlobalAttributes},
    model::{AttrParse, AttrSpec, Attrs, Fragment, Node, Schema},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};
mod files;
pub(crate) use files::Picture;

pub(crate) const SPELLING: &str = "texziWikiImage";
const CACHE_KEY: &str = "texzi.document.wiki-images";
const MAX_TARGETS: usize = 256;
const MAX_TOKEN: usize = 2048;

pub(super) fn extension() -> Extension {
    Extension::new("texziWikiImages").add_global_attributes(|_| {
        let mut attr = AttrSpec::default();
        attr.default = Some(Value::Null);
        attr.rendered = false;
        attr.parse_html = Some(AttrParse::Skip);
        vec![GlobalAttributes::new(
            vec!["image".into()],
            vec![(SPELLING.into(), attr)],
        )]
    })
}

#[derive(Default)]
pub(crate) struct Scope {
    document: Option<PathBuf>,
    known: Mutex<HashMap<PathBuf, Option<Arc<Picture>>>>,
    // Keep only four previously shown bounded images warm after unmount.
    warm: Arc<Mutex<std::collections::VecDeque<Arc<str>>>>,
}
impl Scope {
    pub(crate) fn for_document(path: Option<PathBuf>) -> Self {
        let document = path.filter(|p| {
            local_file(p)
                && p.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown")
                })
        });
        Self {
            document,
            ..Default::default()
        }
    }
    pub(crate) fn document(&self) -> Option<&Path> {
        self.document.as_deref()
    }
    fn picture(&self, name: &Path) -> Option<Arc<Picture>> {
        let Some(parent) = self.document().and_then(Path::parent) else {
            return None;
        };
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = known.get(name) {
            return found.clone();
        }
        if known.len() >= MAX_TARGETS {
            return None;
        }
        // Only probe the named file. An unrelated keystroke/reparse never
        // reopens it. A new document scope retries missing files.
        let found = Picture::open(parent, name, self.warm.clone()).map(Arc::new);
        known.insert(name.to_owned(), found.clone());
        found
    }
    #[cfg(test)]
    pub(crate) fn content_reads(&self) -> usize {
        self.known
            .lock()
            .unwrap()
            .values()
            .flatten()
            .map(|p| p.reads())
            .sum()
    }
    #[cfg(test)]
    pub(crate) fn probes(&self) -> usize {
        self.known.lock().unwrap().len()
    }
}
fn context(schema: &Schema) -> Arc<Mutex<Option<Arc<Scope>>>> {
    schema.cached(CACHE_KEY, || Mutex::new(None))
}
fn local_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        path.is_absolute()
            && !path.components().any(|c| matches!(c, Component::ParentDir))
            && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}
pub(crate) fn asset(node: &Node, document: Option<&Path>) -> Option<(Arc<Picture>, Option<f32>)> {
    let raw = node.attrs().get(SPELLING)?.as_str()?;
    let (name, width) = target(raw)?;
    let scope = context(node.ty().schema()).lock().ok()?.clone()?;
    let document = document?;
    if scope.document() != Some(document) {
        return None;
    }
    Some((scope.picture(Path::new(name))?, width))
}
pub(crate) fn bind(schema: &Schema, scope: Arc<Scope>) -> bool {
    let ctx = context(schema);
    let mut old = ctx.lock().unwrap_or_else(|e| e.into_inner());
    if old
        .as_ref()
        .is_some_and(|previous| Arc::ptr_eq(previous, &scope))
    {
        return false;
    }
    *old = Some(scope);
    true
}
pub(crate) fn picture_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        "jpeg" | "jpg" => Some("image/jpeg"),
        _ => None,
    }
}

fn target(raw: &str) -> Option<(&str, Option<f32>)> {
    let (name, width) = reference(raw)?;
    picture_mime(Path::new(name))?;
    Some((name, width))
}

// Keep authored local embeds reversible even when no image is available.
// A non-image fallback never enters the image loader.
fn reference(raw: &str) -> Option<(&str, Option<f32>)> {
    if raw.len() > MAX_TOKEN {
        return None;
    }
    let inner = raw.strip_prefix("![[")?.strip_suffix("]]")?;
    if inner.contains(['[', ']', '\r', '\n', '\0']) {
        return None;
    }
    let (name, suffix) = inner
        .split_once('|')
        .map_or((inner, None), |(n, s)| (n, Some(s)));
    let name = name.trim();
    if name.is_empty() || name.contains(['#', '^', ':']) {
        return None;
    }
    let relative = name.strip_prefix("./").unwrap_or(name);
    if !relative
        .split('/')
        .all(super::markdown_wiki::local_page_name)
    {
        return None;
    }
    let width = suffix
        .and_then(|s| s.split('x').next()?.trim().parse::<f32>().ok())
        .filter(|w| w.is_finite() && *w > 0.);
    Some((name, width))
}
struct Candidate {
    rich: Range<usize>,
    source: Range<usize>,
    image: Node,
}
fn collect(
    ast: &mdast::Node,
    source: &str,
    map: &TextMap,
    schema: &Schema,
    out: &mut Vec<Candidate>,
) {
    let children = match ast {
        mdast::Node::Paragraph(p) => &p.children,
        mdast::Node::TableCell(c) => &c.children,
        _ => {
            if let Some(children) = ast.children() {
                for child in children {
                    collect(child, source, map, schema, out)
                }
            }
            return;
        }
    };
    let [mdast::Node::Text(body)] = children.as_slice() else {
        return;
    };
    let Some(pos) = body.position.as_ref() else {
        return;
    };
    let Some(raw) = source.get(pos.start.offset..pos.end.offset) else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed != body.value.trim() {
        return;
    }
    let Some((name, width)) = reference(trimmed) else {
        return;
    };
    let start = pos.start.offset + raw.len() - raw.trim_start().len();
    // Some parser text leaves exclude the escape glyph or code delimiter
    // from their own span. Only promote the author's standalone literal.
    if source[..start].ends_with(['\\', '`']) {
        return;
    }
    if let mdast::Node::Paragraph(paragraph) = ast
        && !paragraph
            .position
            .as_ref()
            .and_then(|p| source.get(p.start.offset..p.end.offset))
            .is_some_and(|s| s.trim() == trimmed)
    {
        return;
    }
    let span = start..start + trimmed.len();
    let Some(rich) = map.rich_span_of_source(&span) else {
        return;
    };
    let attrs = Attrs::from([
        ("src".into(), name.into()),
        ("alt".into(), name.into()),
        (
            "width".into(),
            width.map(Value::from).unwrap_or(Value::Null),
        ),
        (SPELLING.into(), trimmed.into()),
    ]);
    if let Ok(image) = schema.node("image", Some(attrs), Fragment::empty(), vec![]) {
        out.push(Candidate {
            rich,
            source: span,
            image,
        });
    }
}
fn byte(text: &str, offset: usize) -> Option<usize> {
    let mut at = 0;
    for (idx, c) in text.char_indices() {
        if at == offset {
            return Some(idx);
        }
        at += c.len_utf16();
    }
    (at == offset).then_some(text.len())
}
fn rewrite(
    node: &Node,
    base: usize,
    candidates: &[Candidate],
    out: &mut Vec<Node>,
    accepted: &mut Vec<(Range<usize>, Range<usize>)>,
) {
    if candidates.is_empty() {
        out.push(node.clone());
        return;
    }
    if let Some(s) = node.text() {
        if !node.marks().is_empty() {
            out.push(node.clone());
            return;
        }
        let mut at = 0;
        for plan in candidates {
            let Some(start) = plan.rich.start.checked_sub(base).and_then(|n| byte(s, n)) else {
                continue;
            };
            let Some(end) = plan.rich.end.checked_sub(base).and_then(|n| byte(s, n)) else {
                continue;
            };
            if start < at || plan.image.attrs()[SPELLING].as_str() != s.get(start..end) {
                continue;
            }
            if start > at {
                out.push(node.with_text(&s[at..start]));
            }
            out.push(plan.image.clone());
            accepted.push((plan.rich.clone(), plan.source.clone()));
            at = end;
        }
        if at < s.len() {
            out.push(node.with_text(&s[at..]));
        }
    } else {
        let mut children = Vec::new();
        node.for_each(&mut |child, offset, _| {
            let start = base + 1 + offset;
            let end = start + child.node_size();
            let a = candidates.partition_point(|c| c.rich.end <= start);
            let z = candidates.partition_point(|c| c.rich.start < end);
            rewrite(child, start, &candidates[a..z], &mut children, accepted);
        });
        out.push(node.copy(Fragment::from(children)));
    }
}
pub(super) fn display(ast: &mdast::Node, source: &str, node: &mut Node, map: &mut TextMap) {
    let schema = node.ty().schema();
    let Some(scope) = context(schema)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    else {
        return;
    };
    if scope.document().is_none() {
        return;
    }
    let mut candidates = Vec::new();
    collect(ast, source, map, schema, &mut candidates);
    if candidates.is_empty() {
        return;
    }
    let mut rebuilt = Vec::new();
    let mut accepted = Vec::new();
    rewrite(node, 0, &candidates, &mut rebuilt, &mut accepted);
    if accepted.is_empty() {
        return;
    }
    *node = rebuilt.pop().expect("one root block");
    let mut delta = 0;
    let mut edits = Vec::new();
    let mut new_atoms = Vec::new();
    for (r, span) in accepted {
        let at = r.start - delta;
        new_atoms.push(Unit {
            rich: at..at + 1,
            source: span,
        });
        delta += r.len() - 1;
        edits.push((r, delta));
    }
    let mut text_count = 0;
    let mut i = 0;
    let split = map.inline_start;
    map.units.edit(|units| {
        units.retain_mut(|u| {
            let is_text = i < split;
            i += 1;
            let n = edits.partition_point(|(r, _)| r.end <= u.rich.start);
            if edits.get(n).is_some_and(|(r, _)| r.start < u.rich.end) {
                return false;
            }
            let by = n.checked_sub(1).map_or(0, |p| edits[p].1);
            u.rich.start -= by;
            u.rich.end -= by;
            text_count += usize::from(is_text);
            true
        });
        units.extend(new_atoms);
        units[text_count..].sort_by_key(|u| u.rich.start);
    });
    map.inline_start = text_count;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wiki_picture_paths_are_checked_before_a_file_can_be_opened() {
        for raw in [
            r"![[../x.png]]",
            r"![[a/../x.png]]",
            r"![[\\invalid.test\share\a.png]]",
            r"![[//invalid.test/share/a.png]]",
            r"![[x\y.png]]",
            r"![[C:/a.png]]",
            r"![[a.png:stream]]",
            r"![[dir/CON.png]]",
            r"![[/x.png]]",
            "![[not.pdf]]",
        ] {
            assert_eq!(target(raw), None, "{raw}");
            if raw != "![[not.pdf]]" {
                assert_eq!(reference(raw), None, "{raw}");
            }
        }
        assert_eq!(
            target("![[./普通 子目录/照片.PNG|320x20]]"),
            Some(("./普通 子目录/照片.PNG", Some(320.)))
        );
        assert!(!local_file(Path::new(r"\\invalid.test\share\doc.md")));
    }
}
