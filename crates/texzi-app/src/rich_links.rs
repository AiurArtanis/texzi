//! Visible HTTP(S) links in rich Markdown. Detection and activation do not dispatch edits.
use nsh_base::rich_editor::{
    extensions::link::link_at,
    model::Node,
    state::{
        ClickEvent, Decoration, DecorationSet, EditorState, KeyEvent, Plugin, PluginSpec,
        Transaction,
    },
};
use serde_json::Value;
use std::{
    borrow::Cow,
    fmt,
    ops::Range,
    sync::{Arc, Mutex},
};

const LINK_CLASS: &str = "text-(--iris) underline underline-offset-3";
pub(crate) const OPEN_COMMAND: &str = "texzi.markdown.openCurrentLink";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkTarget {
    /// Absolute rich-document UTF-16 positions, excluding punctuation.
    pub range: Range<usize>,
    pub href: String,
    /// The displayed text of an existing Markdown link. `None` for an automatic URL.
    pub label: Option<String>,
    pub title: Option<String>,
    pub missing_protocol: bool,
}

pub(crate) enum LinkAddress<'a> {
    Web(&'a str),
    Markdown(&'a str),
    Pdf(Cow<'a, str>),
}

impl LinkTarget {
    pub(crate) fn address(&self) -> Result<LinkAddress<'_>, OpenError> {
        if self.label.is_some()
            && !self.missing_protocol
            && scheme_len(&self.href).is_none()
            && let Some(path) = crate::rich_projection::markdown_wiki::markdown_pdf_path(&self.href)
        {
            return Ok(LinkAddress::Pdf(path));
        }
        if self.label.is_some()
            && !self.missing_protocol
            && (self.href.starts_with('#')
                || !self.href.contains([':', '#', '?', '\\'])
                    && !self.href.starts_with('/')
                    && std::path::Path::new(&self.href)
                        .extension()
                        .is_some_and(|ext| {
                            ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
                        }))
        {
            return Ok(LinkAddress::Markdown(&self.href));
        }
        self.validated_url().map(LinkAddress::Web)
    }

    pub(crate) fn validated_url(&self) -> Result<&str, OpenError> {
        if self.missing_protocol {
            return Err(OpenError::MissingProtocol);
        }
        validate_url(&self.href)
    }

    pub(crate) fn accessible_name(&self) -> String {
        match &self.label {
            Some(label) => {
                crate::i18n::format("link.open", &[("label", &label), ("href", &self.href)])
            }
            None => crate::i18n::format("link.automatic", &[("href", &self.href)]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenError {
    Protocol,
    Address,
    MissingProtocol,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol => f.write_str(crate::i18n::text("link.onlyHttpAndHttpsLinksBeOpened")),
            Self::Address => f.write_str(crate::i18n::text("link.invalidLinkAddress")),
            Self::MissingProtocol => {
                f.write_str(crate::i18n::text("link.includeAnExplicitHttpOrPrefixFirst"))
            }
        }
    }
}

fn scheme_len(text: &str) -> Option<usize> {
    [b"https://".as_slice(), b"http://".as_slice()]
        .into_iter()
        .find(|head| {
            text.as_bytes()
                .get(..head.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(head))
        })
        .map(<[u8]>::len)
}

fn validate_url(text: &str) -> Result<&str, OpenError> {
    let prefix = scheme_len(text).ok_or(OpenError::Protocol)?;
    // The URL parser can repair a missing authority or discard controls.
    // Present an invalid address instead of opening a different spelling.
    if text[prefix..].is_empty()
        || text[prefix..].starts_with(['/', '?', '#'])
        || text
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return Err(OpenError::Address);
    }
    let url = url::Url::parse(text).map_err(|_| OpenError::Address)?;
    url.host_str().ok_or(OpenError::Address)?;
    Ok(text)
}

fn boundary(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            ch,
            '\'' | '"' | '<' | '>' | '\\' | '、' | '。' | '〈' | '〉' | '《' | '》' | '「' | '」'
                | '『' | '』' | '【' | '】' | '〔' | '〕' | '〖' | '〗' | '〘' | '〙' | '〚'
                | '〛' | '“' | '”' | '‘' | '’' | '—' | '…' | '・'
                | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}'
                | '\u{ff5b}'..='\u{ff65}'
        )
}

fn opener(ch: char) -> Option<usize> {
    ['(', '[', '{'].iter().position(|&open| open == ch)
}

fn closer(ch: char) -> Option<usize> {
    [')', ']', '}'].iter().position(|&close| close == ch)
}

fn scan_urls(text: &str, mut found: impl FnMut(Range<usize>, &str)) {
    #[cfg(test)]
    decoration_tests::scanned(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if !matches!(ch, 'h' | 'H') || scheme_len(&text[start..]).is_none() {
            continue;
        }
        if text[..start].chars().next_back().is_some_and(|prev| {
            prev.is_ascii_alphanumeric() || matches!(prev, '_' | '@' | '.' | '-' | '/' | '+' | ':')
        }) {
            continue;
        }

        let mut balance = [0isize; 3];
        while let Some((_, next)) = chars.next_if(|&(_, next)| !boundary(next)) {
            if let Some(index) = opener(next) {
                balance[index] += 1;
            } else if let Some(index) = closer(next) {
                balance[index] -= 1;
            }
        }
        let end = chars.peek().map_or(text.len(), |&(pos, _)| pos);
        let mut tail = end;
        for (offset, ch) in text[start..end].char_indices().rev() {
            if let Some(index) = closer(ch).filter(|&index| balance[index] < 0) {
                balance[index] += 1;
            } else if !matches!(ch, '.' | ',' | ';' | ':' | '!' | '?') {
                break;
            }
            tail = start + offset;
        }
        let candidate = &text[start..tail];
        if validate_url(candidate).is_ok() {
            found(start..tail, candidate);
        }
    }
}

fn plain_text(node: &Node) -> Option<&str> {
    (!node
        .marks()
        .iter()
        .any(|mark| matches!(mark.ty.name(), "link" | "code")))
    .then(|| node.text())
    .flatten()
}

fn auto_links(block: &Node, content_start: usize, mut visit: impl FnMut(LinkTarget)) {
    let mut text = Cow::Borrowed("");
    let mut run_start = content_start;
    let mut pos = content_start;
    let mut scan = |text: &str, mut next: usize| {
        let mut previous_end = 0;
        scan_urls(text, |bytes, href| {
            let from = next + text[previous_end..bytes.start].encode_utf16().count();
            let to = from + href.encode_utf16().count();
            visit(LinkTarget {
                range: from..to,
                href: href.into(),
                label: None,
                title: None,
                missing_protocol: false,
            });
            previous_end = bytes.end;
            next = to;
        });
    };
    for child in block.content().iter() {
        if let Some(next) = plain_text(child) {
            if text.is_empty() {
                run_start = pos;
                text = Cow::Borrowed(next);
            } else {
                text.to_mut().push_str(next);
            }
        } else if !text.is_empty() {
            scan(&text, run_start);
            text = Cow::Borrowed("");
        }
        pos += child.node_size();
    }
    scan(&text, run_start);
}

pub(crate) fn target_at(doc: &Node, pos: usize) -> Option<LinkTarget> {
    let resolved = doc.resolve(pos).ok()?;
    let parent = resolved.parent();
    if !parent.is_textblock() || parent.ty().spec().code {
        return None;
    }
    if let Some(mark_type) = doc.ty().schema().mark_type("link")
        && let Some((mark, from, to)) = link_at(doc, pos, &mark_type)
        && (from..to).contains(&pos)
        && let Some(href) = mark.attrs().get("href").and_then(Value::as_str)
    {
        return Some(LinkTarget {
            range: from..to,
            label: Some(doc.text_between(from, to, Some(" "), None)),
            href: href.into(),
            title: mark
                .attrs()
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            missing_protocol: false,
        });
    }
    let mut hit = None;
    auto_links(parent, resolved.start(resolved.depth), |target| {
        if target.range.contains(&pos) {
            hit = Some(target);
        }
    });
    hit
}

pub(crate) fn selection_target(state: &EditorState) -> Option<LinkTarget> {
    target_at(state.doc(), state.selection().cursor()?.pos)
}

type MarkedSource<'a> = dyn Fn(&Node, usize, LinkTarget) -> Option<LinkTarget> + 'a;

pub(crate) fn resolved_target(
    doc: &Node,
    pos: usize,
    marked_source: &MarkedSource<'_>,
) -> Option<LinkTarget> {
    let target = target_at(doc, pos)?;
    if target.label.is_some() {
        marked_source(doc, pos, target).filter(|target| target.range.contains(&pos))
    } else {
        Some(target)
    }
}

struct CachedLinks {
    doc: Node,
    /// The language of the hints.
    language: crate::i18n::Language,
    decorations: DecorationSet,
    /// For each block of the document.
    blocks: Vec<BlockLinks>,
}

/// What a block adds, by positions from its own start. A block that stays the
/// same does not have to be looked through again.
#[derive(Clone)]
struct BlockLinks {
    links: Arc<[Decoration]>,
    /// The source resolver or the opener did not take an explicit link. Either
    /// can do so for the next document, and has to be asked again.
    pending: bool,
}

impl CachedLinks {
    /// How many blocks at the start and at the end are still the same.
    fn unchanged(&self, doc: &Node) -> (usize, usize) {
        let (old, new) = (self.doc.content(), doc.content());
        let same = |(old, new): &(&Node, &Node)| {
            #[cfg(test)]
            decoration_tests::compared();
            old.ptr_eq(new)
        };
        let before = old.iter().zip(new.iter()).take_while(same).count();
        let rest = self.doc.child_count().min(doc.child_count()) - before;
        let (old, new) = (old.children().iter().rev(), new.children().iter().rev());
        let behind = old.zip(new).take(rest).take_while(same).count();
        (before, behind)
    }
}

#[cfg(test)]
fn decorate(
    doc: &Node,
    can_open: &dyn Fn(&LinkTarget) -> bool,
    marked_source: &MarkedSource<'_>,
) -> DecorationSet {
    scan_document(doc, can_open, marked_source, None).decorations
}

fn scan_document(
    doc: &Node,
    can_open: &dyn Fn(&LinkTarget) -> bool,
    marked_source: &MarkedSource<'_>,
    previous: Option<&CachedLinks>,
) -> CachedLinks {
    let count = doc.child_count();
    let language = crate::i18n::current();
    let previous = previous.filter(|cache| cache.language == language);
    let (before, behind) = previous.map_or((0, 0), |cache| cache.unchanged(doc));
    let mut blocks = Vec::with_capacity(count);
    let mut decorations = Vec::new();
    let mut pos = 0;
    for (i, node) in doc.content().iter().enumerate() {
        let known = previous.and_then(|cache| match i {
            _ if i < before => cache.blocks.get(i),
            _ if i >= count - behind => cache.blocks.get(i + cache.blocks.len() - count),
            _ => None,
        });
        let block = match known.filter(|known| !known.pending) {
            Some(known) => known.clone(),
            None => scan_block(doc, node, pos, can_open, marked_source),
        };
        decorations.extend(block.links.iter().map(|link| Decoration {
            from: pos + link.from,
            to: pos + link.to,
            ..link.clone()
        }));
        blocks.push(block);
        pos += node.node_size();
    }
    CachedLinks {
        doc: doc.clone(),
        language,
        decorations: DecorationSet::create(doc, decorations),
        blocks,
    }
}

fn scan_block(
    doc: &Node,
    block: &Node,
    start: usize,
    can_open: &dyn Fn(&LinkTarget) -> bool,
    marked_source: &MarkedSource<'_>,
) -> BlockLinks {
    let mut result = Vec::new();
    let mut pending = false;
    let mut add = |target: LinkTarget| {
        let title = target
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty());
        let mut attrs = vec![
            ("aria-label".into(), Value::from(target.accessible_name())),
            (
                "data-link-title".into(),
                title.map_or_else(
                    || Value::from(crate::i18n::text("link.ctrlClickToOpen")),
                    |title| Value::from(crate::i18n::format("link.click", &[("title", &title)])),
                ),
            ),
            ("data-link-href".into(), Value::from(target.href)),
        ];
        if target.label.is_none() {
            attrs.push(("class".into(), Value::from(LINK_CLASS)));
        }
        result.push(Decoration::inline(
            target.range.start - start,
            target.range.end - start,
            attrs.into_iter().collect(),
        ));
    };
    let mut visit = |node: &Node, pos: usize| {
        #[cfg(test)]
        decoration_tests::visited();
        if node.ty().spec().code {
            return false;
        }
        if node.is_textblock() {
            auto_links(node, pos + 1, &mut add);
            let mut at = pos + 1;
            for child in node.content().iter() {
                let end = at + child.node_size();
                if child.marks().iter().any(|mark| mark.ty.name() == "link") {
                    let mut next = at;
                    while next < end {
                        let Some(target) = resolved_target(doc, next, marked_source) else {
                            pending = true;
                            break;
                        };
                        let past = target.range.end;
                        if target.range.start == next && target.label.is_some() {
                            if can_open(&target) {
                                add(target);
                            } else {
                                // An address that nothing opens stays one.
                                pending |= target.address().is_ok();
                            }
                        }
                        next = past;
                    }
                }
                at = end;
            }
            return false;
        }
        true
    };
    if visit(block, start) {
        block.descendants(&mut |node, pos, _, _| visit(node, start + 1 + pos));
    }
    BlockLinks {
        links: result.into(),
        pending,
    }
}

struct RichLinks<F, V, R> {
    open: F,
    can_open: V,
    marked_source: R,
    cache: Mutex<Option<CachedLinks>>,
}

fn precise_target(
    doc: &Node,
    pos: usize,
    on_text_range: &dyn Fn(usize, usize) -> bool,
    marked_source: &MarkedSource<'_>,
) -> Option<LinkTarget> {
    // The nearest caret can be past the glyph's trailing half. The actual
    // text boxes distinguish that from adjacent text or empty paper.
    let hit = |at| {
        resolved_target(doc, at, marked_source)
            .filter(|link| on_text_range(link.range.start, link.range.end))
    };
    hit(pos).or_else(|| pos.checked_sub(1).and_then(hit))
}

impl<F, V, R> PluginSpec for RichLinks<F, V, R>
where
    F: Fn(&LinkTarget) -> bool + Send + Sync,
    V: Fn(&LinkTarget) -> bool + Send + Sync,
    R: Fn(&Node, usize, LinkTarget) -> Option<LinkTarget> + Send + Sync + 'static,
{
    fn decorations(&self, state: &EditorState) -> Option<DecorationSet> {
        let mut cache = self.cache.lock().ok()?;
        if let Some(previous) = &*cache
            && previous.doc.ptr_eq(state.doc())
            && previous.language == crate::i18n::current()
        {
            return Some(previous.decorations.clone());
        }
        let next = scan_document(
            state.doc(),
            &self.can_open,
            &self.marked_source,
            cache.as_ref(),
        );
        let result = next.decorations.clone();
        *cache = Some(next);
        Some(result)
    }

    fn completed_click_target(
        &self,
        state: &EditorState,
        pos: usize,
        event: &ClickEvent,
        on_text_range: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Range<usize>> {
        if event.button != 0 || !event.ctrl || event.alt || event.shift || event.meta {
            return None;
        }
        precise_target(state.doc(), pos, on_text_range, &self.marked_source).map(|link| link.range)
    }

    fn handle_completed_click(
        &self,
        state: &EditorState,
        range: Range<usize>,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        resolved_target(state.doc(), range.start, &self.marked_source)
            .filter(|link| link.range == range)
            .is_some_and(|link| (self.open)(&link))
    }

    fn shows_link_cursor(
        &self,
        state: &EditorState,
        pos: usize,
        on_text_range: &dyn Fn(usize, usize) -> bool,
    ) -> bool {
        precise_target(state.doc(), pos, on_text_range, &self.marked_source)
            .is_some_and(|link| (self.can_open)(&link))
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        event: &KeyEvent,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        if event.key != "Enter" || !event.ctrl || event.alt || event.shift || event.meta {
            return false;
        }
        let Some(cursor) = state.selection().cursor() else {
            return false;
        };
        let Some(link) = resolved_target(state.doc(), cursor.pos, &self.marked_source) else {
            return false;
        };
        (self.open)(&link);
        true
    }
}

pub(crate) fn plugin(
    open: impl Fn(&LinkTarget) -> bool + Send + Sync + 'static,
    can_open: impl Fn(&LinkTarget) -> bool + Send + Sync + 'static,
    marked_source: impl Fn(&Node, usize, LinkTarget) -> Option<LinkTarget> + Send + Sync + 'static,
) -> Plugin {
    Arc::new(RichLinks {
        open,
        can_open,
        marked_source,
        cache: Mutex::new(None),
    })
}

#[cfg(test)]
mod decoration_tests;
#[cfg(test)]
mod tests;
