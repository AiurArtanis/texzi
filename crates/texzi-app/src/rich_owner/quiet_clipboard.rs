//! Translate only the incoming clipboard fragment. The surrounding source,
//! transaction, resource drops and undo remain owned by the mounted editor.
use nsh_base::editor::ExternalDocument;
use nsh_base::rich_editor::{
    formats::{MarkdownFormat, slice_from_text},
    model::{Node, Slice},
    state::{EditorState, KeyEvent, Plugin, PluginKey, PluginSpec, Transaction},
};
use nsh_core::prelude::{clipboard_string, spawn};
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, Marks},
};
use std::sync::Arc;

#[cfg(test)]
#[path = "quiet_clipboard/tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "quiet_clipboard/tail_tests.rs"]
mod tail_tests;

#[cfg(all(test, windows))]
#[path = "quiet_clipboard/matrix_tests.rs"]
mod matrix_tests;

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(QuietClipboard { owner })
}

struct QuietClipboard {
    owner: u64,
}

impl PluginSpec for QuietClipboard {
    fn key(&self) -> PluginKey {
        PluginKey::new("texziQuietClipboard")
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        key: &KeyEvent,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        let modified = key.mod_key && key.shift && !key.alt;
        // Quiet's PC bindings reserve Ctrl+Shift+C for inline code.
        let copy = if key.meta { "c" } else { "m" };
        if modified && key.key.eq_ignore_ascii_case(copy) {
            if let Some(owner) = super::owner(self.owner)
                && let Err(message) = owner.send_markdown_clip()
            {
                owner.status.set(message);
            }
            return true;
        }
        if modified && !key.meta && key.key.eq_ignore_ascii_case("c") && state.selection().empty() {
            if let Some(owner) = super::owner(self.owner)
                && !owner.session.composing()
                && !owner.native.is_composing()
                && let Some(mark) = state.schema().mark_type("code")
            {
                return nsh_base::rich_editor::commands::toggle_mark(mark, None, true)(
                    state,
                    Some(dispatch),
                );
            }
            return true;
        }
        if !key.mod_key || !key.shift || key.alt || !key.key.eq_ignore_ascii_case("v") {
            return false;
        }
        if let Some(ticket) = PasteDestination::capture(self.owner) {
            let text = clipboard_string();
            spawn(async move {
                ticket.apply(&text.await);
            });
        }
        true
    }

    fn delete_copied_selection(
        &self,
        state: &EditorState,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if state
            .selection()
            .as_custom::<nsh_base::rich_editor::tables::CellSelection>()
            .is_none()
        {
            return false;
        }
        if let Some(owner) = super::owner(self.owner)
            && !owner.session.composing()
            && !owner.native.is_composing()
        {
            match crate::rich_projection::table_clear::transaction(state) {
                Ok(tr) if tr.doc_changed() => dispatch(tr),
                Err(error) => owner.status.set(error),
                _ => {}
            }
        }
        true
    }

    fn prefer_content_to_bitmap(&self, state: &EditorState, text: &str, html: &str) -> bool {
        // Code accepts literal text. A bitmap with no text leaves it intact.
        if state.selection().resolved_from().parent().ty().spec().code {
            return true;
        }
        if html.is_empty() {
            return false;
        }
        use quiet_core::paste::{ClipboardHtmlContent, clipboard_html_content};
        match clipboard_html_content(html, 256) {
            Some(ClipboardHtmlContent::NativeSlice) => true,
            Some(ClipboardHtmlContent::External(blocks)) => {
                let blocks = quiet_core::markdown::keepable(blocks);
                !quiet_core::paste::has_math(text)
                    && !blocks.is_empty()
                    && !html_restates_text(&blocks, text)
                    && !blocks
                        .iter()
                        .all(|b| matches!(b.kind, BlockKind::Image { .. }))
            }
            None => false,
        }
    }

    fn clipboard_text_parser(
        &self,
        state: &EditorState,
        text: &str,
        _: &nsh_base::rich_editor::model::ResolvedPos,
        plain: bool,
    ) -> Option<Slice> {
        if plain {
            return None;
        }
        match crate::rich_projection::table_matrix::tsv_slice(state, text) {
            Ok(slice) => slice,
            Err(error) => {
                if let Some(owner) = super::owner(self.owner) {
                    owner.status.set(error);
                }
                Some(Slice::empty())
            }
        }
    }

    fn transform_copied(&self, state: &EditorState, slice: Slice) -> Slice {
        let owner = super::owner(self.owner);
        crate::rich_projection::wiki_transfer::copy(state, slice, |at| {
            let owner = owner.as_ref()?;
            let projection = owner.projection.borrow();
            let (_, link) = projection.wiki_at(state.doc(), at)?;
            Some(link)
        })
    }

    fn transform_copied_html(&self, state: &EditorState, slice: &Slice, html: String) -> String {
        match super::owner(self.owner) {
            Some(owner) if state.selection().content() == *slice => owner.stamped_copy(state, html),
            _ => html,
        }
    }

    fn handle_paste(
        &self,
        state: &EditorState,
        slice: &Slice,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if let Some(result) = crate::rich_projection::wiki_transfer::paste(state, slice) {
            if let Some(owner) = super::owner(self.owner)
                && !owner.session.composing()
                && !owner.native.is_composing()
            {
                match result {
                    Ok(tr) => dispatch(tr),
                    Err(error) => owner.status.set(error),
                }
            }
            return true;
        }
        if slice.content.size() == 0 && nsh_base::rich_editor::tables::is_in_table(state) {
            // A refused clipboard parser cannot turn an empty slice into a delete.
            return true;
        }
        let Some(result) = crate::rich_projection::table_matrix::paste(state, slice) else {
            return false;
        };
        if let Some(owner) = super::owner(self.owner)
            && !owner.session.composing()
            && !owner.native.is_composing()
        {
            match result {
                Ok(tr) => dispatch(tr),
                Err(error) => owner.status.set(error),
            }
        }
        true
    }

    fn clipboard_content_parser(
        &self,
        state: &EditorState,
        text: &str,
        html: &str,
        plain: bool,
    ) -> Option<Slice> {
        let selection = state.selection();
        let from = selection.resolved_from();
        let parent = from.parent();
        let text_target = selection.as_text().is_some() && parent.is_textblock();
        if plain || parent.ty().spec().code {
            if !text_target || text.is_empty() {
                return None;
            }
            let literal = Block::new(
                BlockKind::Code {
                    lang: String::new(),
                    caption: None,
                    wrap: false,
                    show_code: true,
                },
                Default::default(),
            );
            let mut core = clipboard_core(vec![literal]);
            core.paste_text(text);
            return Some(slice_from_text(
                state.schema(),
                &core.doc.blocks[0].text.text,
                from,
            ));
        }

        // Parse table destinations with the native schema so external and
        // internal HTML retain their cell structure for handle_paste.
        let last = selection.resolved_to();
        let table_cell = |pos: &nsh_base::rich_editor::model::ResolvedPos| {
            (1..=pos.depth).any(|depth| {
                matches!(
                    pos.node(depth).ty().name(),
                    "table" | "tableCell" | "tableHeader"
                )
            })
        };
        let native_target = !text_target || table_cell(from) || table_cell(last);
        let compare_text = !html.is_empty() && !text.is_empty();
        if native_target && !compare_text {
            if html.is_empty() && text_target && selection.empty() && table_cell(from) {
                return cell_link_slice(state, text);
            }
            return None;
        }
        let blocks = if html.is_empty() {
            Vec::new()
        } else {
            // None delegates native slices (including their private metadata).
            quiet_core::paste::external_html_to_blocks(html, 256)?
        };
        if compare_text && missing_plain_tail(&blocks, text) {
            // None would let the native parser insert the same short fragment.
            // Consume the paste without dispatching even a selection deletion.
            if let Some(owner) = super::owner(self.owner) {
                owner.status.set(
                    crate::i18n::text(
                        "richCommand.cannotPreserveTheOriginalSourceOriginalUnchanged",
                    )
                    .into(),
                );
            }
            return Some(Slice::empty());
        }
        if native_target {
            return None;
        }
        // Pasting one URL onto selected text is the existing link command.
        // Its options and URI checks remain authoritative.
        if !selection.empty()
            && (html.is_empty() || html_restates_text(&blocks, text))
            && !text.chars().any(char::is_whitespace)
            && nsh_base::rich_editor::extensions::link::find_links(text, "https", &[])
                .iter()
                .any(|link| link.value == text)
        {
            return None;
        }
        // Quiet's inline reader discards a final ')' even when it
        // belongs to the URL. Bind one full token to one native link;
        // never pass a changed label or destination through its writer.
        if selection.empty()
            && html.is_empty()
            && from.depth == 1
            && parent.ty().name() == "paragraph"
            && text.contains(['(', ')'])
            && text.split_once("://").is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
            })
            && !text.chars().any(char::is_whitespace)
        {
            use nsh_base::rich_editor::{extensions::link, model::Attrs};
            if link::find_links(text, "https", &[])
                .iter()
                .any(|link| link.value == text && link.href == text)
                && link::is_allowed_uri(text, &[])
                && link::link_options(state)
                    .is_none_or(|options| options.allows(text) && options.auto_links(text))
                && let Some(ty) = state.schema().mark_type("link")
            {
                let mut attrs = Attrs::new();
                attrs.insert("href".into(), text.into());
                if let Ok(mark) = ty.create(Some(attrs)) {
                    let node = state.schema().text(text, vec![mark]);
                    return Some(Slice::new(vec![node].into(), 0, 0));
                }
            }
            return Some(slice_from_text(state.schema(), text, from));
        }
        let mut core = clipboard_core(vec![Block::text("")]);
        let use_html = !blocks.is_empty() && !html_restates_text(&blocks, text);
        if use_html {
            if !blocks.iter().all(supported) {
                return None;
            }
            core.paste_blocks(blocks);
        } else if text.is_empty() {
            return Some(Slice::empty());
        } else if parent.ty().name() == "paragraph"
            && parent.content().size() == 0
            && selection.empty()
        {
            // An empty list item or quote skips its own type's Markdown rule,
            // matching Quiet's paste_markdown destination policy.
            if from.depth == 1 {
                core.paste_markdown(text);
            } else {
                let mut off = quiet_core::paste::Off::default();
                for depth in (1..from.depth).rev() {
                    match from.node(depth).ty().name() {
                        "bulletList" if !off.ordered && !off.todo => off.bullet = true,
                        "orderedList" if !off.bullet && !off.todo => off.ordered = true,
                        "taskList" if !off.bullet && !off.ordered => off.todo = true,
                        "blockquote" => off.quote = true,
                        _ => {}
                    }
                }
                let parsed = quiet_core::paste::markdown_to_blocks(text, off);
                if parsed.is_empty() {
                    core.paste_text(text);
                } else {
                    core.paste_blocks(parsed);
                }
            }
        } else {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            core.paste_blocks(quiet_core::paste::markdown_inline_lines(&normalized));
        }

        if !core.doc.blocks.iter().all(supported) {
            return None;
        }
        if core.doc.blocks.iter().all(|b| {
            matches!(b.kind, BlockKind::Text)
                && b.children.is_empty()
                && b.text.spans().all(|(_, m)| *m == Marks::default())
        }) {
            let lines: Vec<_> = core
                .doc
                .blocks
                .iter()
                .map(|b| b.text.text.as_str())
                .collect();
            let parsed = lines.join("\n");
            // The native text contract preserves literal tabs. Quiet expands
            // them while looking for Markdown; restore them only if that was
            // the sole change and the result contains no marks or structure.
            if !use_html && text.contains('\t') {
                let literal = text.replace("\r\n", "\n").replace('\r', "\n");
                let mut previous_tab = false;
                let expanded: String = literal
                    .chars()
                    .filter_map(|ch| {
                        let repeated = previous_tab && ch == '\t';
                        previous_tab = ch == '\t';
                        (!repeated).then_some(if previous_tab { ' ' } else { ch })
                    })
                    .collect();
                if expanded == parsed {
                    return Some(slice_from_text(state.schema(), &literal, from));
                }
            }
            return Some(slice_from_text(state.schema(), &parsed, from));
        }
        // Serialize the new fragment alone. Full source never enters Quiet's writer.
        let markdown = quiet_core::markdown::write_file(&core.doc, "", None);
        let fragment = MarkdownFormat::default()
            .keep_bare_web_urls_as_text()
            .parse_fragment(state.schema(), &markdown)
            .ok()?;
        let paragraph =
            |node: Option<&Node>| usize::from(node.is_some_and(|n| n.ty().name() == "paragraph"));
        let open_start = paragraph(fragment.first_child());
        let open_end = paragraph(fragment.last_child());
        if fragment.child_count() == 1 && open_start == 1 {
            return Some(Slice::new(fragment.first_child()?.content().clone(), 0, 0));
        }
        Some(Slice::new(fragment, open_start, open_end))
    }

    fn clipboard_text_serializer(&self, _: &EditorState, slice: &Slice) -> Option<String> {
        // Build a scratch Quiet selection only for ordinary text. Other slices
        // (tables, attachments, hard breaks) keep their native serializers.
        if slice.content.size() == 0 {
            return None;
        }
        let blocks = if slice.content.iter().all(Node::is_text) {
            vec![Block::text(
                &slice
                    .content
                    .iter()
                    .map(Node::text_content)
                    .collect::<String>(),
            )]
        } else {
            slice
                .content
                .iter()
                .map(|n| {
                    (n.is_textblock() && n.content().iter().all(Node::is_text))
                        .then(|| Block::text(&n.text_content()))
                })
                .collect::<Option<Vec<_>>>()?
        };
        let last = blocks.last()?;
        let end = Pos::new(last.id, last.text.len());
        let mut core = clipboard_core(blocks);
        core.sel.head = end;
        core.copied().map(|(text, _)| text)
    }
}

/// What the HTML of another program is worth beside its plain text.
pub(super) enum External {
    /// It only repeats the text.
    Restated,
    Markdown(String),
}

/// `None` leaves the paste to the native parser and its own refusals.
pub(super) fn external(text: &str, html: &str) -> Option<External> {
    let blocks = quiet_core::paste::external_html_to_blocks(html, 256)?;
    if !text.is_empty() && missing_plain_tail(&blocks, text) {
        return None;
    }
    if blocks.is_empty() || html_restates_text(&blocks, text) {
        return (!text.is_empty()).then_some(External::Restated);
    }
    if !blocks.iter().all(supported) {
        return None;
    }
    let mut core = clipboard_core(vec![Block::text("")]);
    core.paste_blocks(blocks);
    let markdown = quiet_core::markdown::write_file(&core.doc, "", None);
    Some(External::Markdown(
        markdown.trim_end_matches('\n').to_owned(),
    ))
}

/// A clipboard read is asynchronous. Bind it to the source view and actual
/// selection that requested it, including when two views share a document.
#[derive(PartialEq, Eq)]
struct PasteDestination {
    owner: u64,
    revision: u64,
    epoch: u64,
    anchor: usize,
    head: usize,
}

impl PasteDestination {
    fn capture(id: u64) -> Option<Self> {
        let owner = super::owner(id)?;
        if !owner.session.is_focused() || owner.session.composing() || owner.native.is_composing() {
            return None;
        }
        let source = owner.native.snapshot().ok()?;
        let state = owner.session.state();
        Some(Self {
            owner: id,
            revision: source.revision,
            epoch: source.view_epoch,
            anchor: state.selection().anchor(),
            head: state.selection().head(),
        })
    }

    fn apply(&self, text: &str) -> bool {
        if text.is_empty() || Self::capture(self.owner).as_ref() != Some(self) {
            return false;
        }
        super::owner(self.owner).is_some_and(|owner| owner.session.paste_text(text))
    }
}

/// Native paste rules can turn bold into a mark yet leave relative Markdown
/// links in the same line as literal text. Accept a single inline paragraph
/// only when the native Markdown writer can reproduce it byte for byte.
/// TSV, private/HTML slices and literal paste keep their own dispatch paths.
fn cell_link_slice(state: &EditorState, text: &str) -> Option<Slice> {
    use nsh_base::rich_editor::extensions::link;

    if !text.contains("](") || text.contains(['\t', '\r', '\n', '|']) {
        return None;
    }
    let format = MarkdownFormat::default().keep_bare_web_urls_as_text();
    let blocks = format.parse_fragment(state.schema(), text).ok()?;
    let [paragraph] = blocks.children() else {
        return None;
    };
    if paragraph.ty().name() != "paragraph" || !paragraph.content().iter().all(Node::is_text) {
        return None;
    }
    let mut relative = false;
    for mark in paragraph.content().iter().flat_map(Node::marks) {
        if mark.ty.name() == "link" {
            let href = mark.attrs.get("href")?.as_str()?;
            if !quiet_core::paste::relative_link(href)
                || !link::is_allowed_uri(href, &[])
                || link::link_options(state).is_some_and(|options| !options.allows(href))
            {
                return None;
            }
            relative = true;
        }
    }
    (relative && format.serialize_fragment(paragraph.content()) == text)
        .then(|| Slice::new(paragraph.content().clone(), 0, 0))
}

fn clipboard_core(blocks: Vec<Block>) -> Core {
    let first = blocks[0].id;
    let mut core = Core::new(Document {
        blocks,
        ..Default::default()
    });
    core.sel = Selection::caret(Pos::new(first, 0));
    core
}

/// Compare only a nonempty prefix of visible characters. The formats may
/// differ, but a shorter external fragment must not silently drop a suffix.
/// Private slices, media labels and inline objects are not comparable text.
fn missing_plain_tail(blocks: &[Block], text: &str) -> bool {
    // A divider has no text in Quiet. Its plain flavor may omit it or
    // spell it as a Markdown thematic break on a line of its own.
    fn divider(plain: &mut std::str::Chars<'_>, original_len: usize) {
        let raw = plain.as_str();
        let rest = raw.trim_start();
        if raw.len() != original_len && !raw[..raw.len() - rest.len()].contains(['\r', '\n']) {
            return;
        }
        let Some(marker @ ('-' | '_' | '*')) = rest.chars().next() else {
            return;
        };
        let line = rest.split(['\r', '\n']).next().unwrap_or_default();
        let mut count = 0usize;
        for ch in line.chars() {
            if ch == marker {
                count += 1;
            } else if !matches!(ch, ' ' | '\t') {
                return;
            }
        }
        if count >= 3 {
            *plain = rest[line.len()..].chars();
        }
    }

    fn consume<'a>(
        blocks: &'a [Block],
        plain: &mut std::str::Chars<'_>,
        original_len: usize,
        last_link: &mut Option<&'a str>,
    ) -> bool {
        for block in blocks {
            if matches!(block.kind, BlockKind::Image { .. }) || block.text.text.contains('\u{fffc}')
            {
                return false;
            }
            if matches!(block.kind, BlockKind::Divider) {
                divider(plain, original_len);
                *last_link = None;
            }
            if !block.text.text.trim().is_empty() {
                *last_link = block
                    .text
                    .spans()
                    .last()
                    .and_then(|(_, marks)| marks.link.as_deref());
            }
            for ch in block.text.text.chars().filter(|c| !c.is_whitespace()) {
                if plain.find(|c| !c.is_whitespace()) != Some(ch) {
                    return false;
                }
            }
            if !consume(&block.children, plain, original_len, last_link) {
                return false;
            }
            if let BlockKind::Table(table) = &block.kind {
                for cell in table.rows.iter().flatten() {
                    if !consume(&cell.blocks, plain, original_len, last_link) {
                        return false;
                    }
                }
            }
        }
        true
    }

    let mut plain = text.chars();
    let mut last_link = None;
    if !consume(blocks, &mut plain, text.len(), &mut last_link)
        || plain.as_str().len() == text.len()
    {
        return false;
    }
    let rest = plain.as_str();
    let tail = rest.trim();
    if tail.is_empty() {
        return false;
    }
    // A plain representation can repeat the final link's destination.
    // Only that exact address can account for the *entire* remaining text.
    if let Some(url) = last_link.filter(|url| !url.is_empty()) {
        if (rest.starts_with(char::is_whitespace) && tail == url)
            || tail.strip_prefix('(').and_then(|s| s.strip_suffix(')')) == Some(url)
            || tail.strip_prefix('<').and_then(|s| s.strip_suffix('>')) == Some(url)
        {
            return false;
        }
    }
    true
}

fn html_restates_text(blocks: &[Block], text: &str) -> bool {
    let [b] = blocks else { return false };
    matches!(b.kind, BlockKind::Text)
        && b.children.is_empty()
        && b.text.text == text.trim()
        && b.text.spans().all(|(_, m)| {
            m.link.as_deref().is_none_or(|link| link == text.trim())
                && Marks {
                    link: None,
                    ..m.clone()
                } == Marks::default()
        })
}

fn supported(block: &Block) -> bool {
    matches!(
        block.kind,
        BlockKind::Text
            | BlockKind::Heading { level: 1..=6, .. }
            | BlockKind::Bullet
            | BlockKind::Ordered { .. }
            | BlockKind::Todo { .. }
            | BlockKind::Code { .. }
            | BlockKind::Quote
            | BlockKind::Divider
    ) && block.text.spans().all(|(_, m)| {
        m.inline.is_none() && !m.underline && m.text_color.is_none() && m.bg_color.is_none()
    }) && block.children.iter().all(supported)
}
