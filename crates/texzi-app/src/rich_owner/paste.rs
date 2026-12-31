//! A paste as source: the clipboard's Markdown goes in at the caret the way it
//! is spelled, and everything around it stays. Table matrices, native slices
//! and other targets without a plain place in the source keep their own ways.
use super::{
    EditorState, RichOwner, live::ordinary_spelling, prepared::Unfinished, quiet_clipboard,
};
use crate::rich_projection::focus::Place;
use nsh_base::rich_editor::{
    extensions::link,
    formats::MarkdownFormat,
    model::{Attrs, Fragment, ResolvedPos},
    tables::CellSelection,
};
use texzi_document::InputKind;
use texzi_markdown::edit::{self, Caret, Decline, Outcome, Plan, tree::Kind};

#[cfg(all(test, windows))]
mod tests;

/// The source of an own copy travels beside its HTML. Other programs ignore
/// the attribute, and a paste here gets back every byte.
const SOURCE: &str = " data-texzi-source=\"";

pub(super) fn stamp(html: String, markdown: &str) -> String {
    let Some(at) = html.find(" data-pm-slice=\"") else {
        return html;
    };
    let mut value = String::with_capacity(markdown.len() + 16);
    for ch in markdown.chars() {
        match ch {
            '&' => value.push_str("&amp;"),
            '"' => value.push_str("&quot;"),
            '<' => value.push_str("&lt;"),
            '>' => value.push_str("&gt;"),
            '\n' => value.push_str("&#10;"),
            '\t' => value.push_str("&#9;"),
            _ => value.push(ch),
        }
    }
    format!("{}{SOURCE}{value}\"{}", &html[..at], &html[at..])
}

pub(super) fn stamped(html: &str) -> Option<String> {
    let (_, rest) = html.split_once(SOURCE)?;
    let (value, _) = rest.split_once('"')?;
    let mut text = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        text.push_str(&rest[..at]);
        let (name, after) = rest[at + 1..].split_once(';')?;
        text.push(match name {
            "amp" => '&',
            "quot" => '"',
            "lt" => '<',
            "gt" => '>',
            "#10" => '\n',
            "#9" => '\t',
            _ => return None,
        });
        rest = after;
    }
    text.push_str(rest);
    Some(lines(&text))
}

fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

impl RichOwner {
    /// A paste of the text alone, as it reads: a character that would be markup
    /// is written with its escape. In code, in shown markup and in a row that is
    /// open as source each character is what it is.
    pub(super) fn paste_plain(&self, text: &str) -> bool {
        self.engage();
        let text = lines(text);
        let state = self.session.state();
        let place = self.projection.borrow().focused().map(|focus| {
            let code = matches!(
                &focus.place,
                Place::Leaf { kind, .. } if matches!(kind, Kind::Code { .. } | Kind::Html)
            );
            code || matches!(focus.place, Place::Row { .. })
        });
        let Some(verbatim) = place else {
            return self.session.paste_text(&text);
        };
        let verbatim = verbatim || self.in_markup(&state);
        let written = if verbatim {
            text.clone()
        } else {
            // Beside text less has to be escaped than at the start of a line.
            let schema = state.schema();
            let spell = |text: &str| ordinary_spelling(schema, text, &[]).0;
            let beside = state.selection().resolved_from().parent_offset > 0;
            let texts = text.split('\n').filter(|line| !line.trim().is_empty());
            let spelled = texts.enumerate().map(|(i, line)| match i == 0 && beside {
                true => spell(&format!("a{line}")).split_off(1),
                false => spell(line),
            });
            spelled.collect::<Vec<_>>().join("\n\n")
        };
        if written.is_empty() || self.write_paste(|_, _, _| Some(Incoming::Text(written))) {
            self.settle();
            return true;
        }
        // The Store was not asked. The caret is at a marker, beside the text.
        self.finishing(|| {
            self.plain();
            self.session.paste_text(&text)
        })
    }

    /// Takes a paste if its Markdown has a place in the source as it is.
    pub(super) fn paste(&self, text: &str, html: &str) -> bool {
        let line = !text.is_empty() && !text.contains(['\r', '\n']);
        let indent = self.settings(&[]).tab_width;
        self.write_paste(|state, row, alone| {
            if line && !row && self.in_markup(state) {
                // The address of a link, a formula: characters, and no new link.
                return Some(Incoming::Text(text.to_owned()));
            }
            incoming(state, text, html, row, alone, indent)
        })
    }

    /// `incoming` hears whether a whole row is open as source, and whether the
    /// place has a line for itself.
    fn write_paste(
        &self,
        incoming: impl FnOnce(&EditorState, bool, bool) -> Option<Incoming>,
    ) -> bool {
        let Some(current) = self.current() else {
            return false;
        };
        let &[(anchor, head)] = current.selections.ranges.as_slice() else {
            return false;
        };
        let state = self.session.state();
        if state.selection().as_custom::<CellSelection>().is_some()
            || state.selection().as_node().is_some()
            || !self.shows(&state, &current.selections)
        {
            return false;
        }
        {
            // The ordinary display has no source to paste into where it shows a
            // block of unknown syntax, or where the selection cuts a mark.
            let p = self.projection.borrow();
            let range = anchor.min(head)..anchor.max(head);
            if p.focused().is_none()
                && (p.is_opaque_at(head) || !range.is_empty() && !p.whole_marks(&range))
            {
                return false;
            }
        }
        let row = self.in_row();
        let caret = Caret { anchor, head };
        let alone = edit::has_line_alone(&self.projection.borrow().source, caret.range());
        let Some(incoming) = incoming(&state, row, alone) else {
            return false;
        };
        let (Incoming::Text(markdown) | Incoming::Blocks(markdown)) = &incoming;
        if row {
            let text = markdown.strip_suffix('\n').unwrap_or(markdown);
            let covered = caret.range();
            if text.contains('\n') || self.projection.borrow().source[covered].contains('\n') {
                self.status
                    .set(crate::i18n::text("table.rowSourceTakesOneLine").into());
                return true;
            }
            let plan = Plan {
                caret: Caret::at(caret.range().start + text.len()),
                edits: vec![(caret.range(), text.to_owned())],
            };
            if let Err(error) = self.commit_plan(&current, plan, InputKind::Paste) {
                self.status.set(error.into());
            }
            return true;
        }
        let outcome = match &incoming {
            Incoming::Text(text) if !text.contains('\n') && self.in_open_line(caret) => {
                Ok(Outcome::Edit(Plan {
                    caret: Caret::at(head + text.len()),
                    edits: vec![(head..head, text.clone())],
                }))
            }
            Incoming::Text(text) => edit::paste(&self.projection.borrow().source, caret, text),
            Incoming::Blocks(text) => {
                edit::paste_blocks(&self.projection.borrow().source, caret, text)
            }
        };
        // One line goes in as if it was typed. A rule, a fence and the line below
        // a heading are text while they show, and an empty line is a place.
        let outcome = match outcome {
            Err(Decline::NotMine) if !markdown.contains('\n') => {
                let p = self.projection.borrow();
                match p.focused().map(|focus| &focus.place) {
                    Some(Place::Leaf { kind, .. }) if *kind != Kind::Table => {
                        let range = caret.range();
                        Ok(Outcome::Edit(Plan {
                            caret: Caret::at(range.start + markdown.len()),
                            edits: vec![(range, markdown.clone())],
                        }))
                    }
                    Some(Place::Blank { .. }) if caret.empty() => {
                        edit::type_on_blank(&p.source, head, markdown)
                    }
                    _ => Err(Decline::NotMine),
                }
            }
            outcome => outcome,
        };
        let plan = match outcome {
            Ok(Outcome::Edit(plan)) if !self.takes_protected(&plan) => plan,
            Err(Decline::Refused(reason)) => {
                self.status.set(reason.into());
                return true;
            }
            _ => return false,
        };
        if edit::cell::escape_bars("", markdown) == *markdown {
            // Its bars were text already where it comes from.
            self.live.pasted.set(None);
        }
        match self.commit_plan(&current, plan, InputKind::Paste) {
            Ok(()) => true,
            Err(Unfinished::NotTaken(error)) => {
                // The Store was not asked; the fitted paste may still work.
                log::info!("source paste passed on: {error}");
                false
            }
            // A second way would paste into a text that is no longer the one
            // it was meant for, or once more into the one that has it already.
            Err(error) => {
                self.status.set(error.into());
                true
            }
        }
    }

    /// Whether the selection is inside of markup, which only this display has.
    fn in_markup(&self, state: &EditorState) -> bool {
        let selection = state.selection();
        let (from, to) = (selection.from(), selection.to());
        let p = self.projection.borrow();
        p.focused().is_some_and(|focus| {
            focus.syntax.iter().any(|markup| match from == to {
                true => markup.start < from && to < markup.end,
                false => markup.start <= from && to <= markup.end,
            })
        })
    }

    /// The exact Markdown of the selection, for the HTML of a copy.
    pub(super) fn stamped_copy(&self, state: &EditorState, html: String) -> String {
        if state.selection().as_custom::<CellSelection>().is_some() || state.selection().empty() {
            return html;
        }
        match self.own_clip_of(state) {
            Some(markdown) => stamp(html, &lines(&markdown)),
            None => html,
        }
    }
}

fn in_cell(pos: &ResolvedPos) -> bool {
    (1..=pos.depth).any(|depth| {
        matches!(
            pos.node(depth).ty().name(),
            "table" | "tableCell" | "tableHeader"
        )
    })
}

enum Incoming {
    /// Text, which can look like Markdown.
    Text(String),
    /// Rendered content, written as Markdown.
    Blocks(String),
}

/// What to insert, or `None` if another way knows better. `alone` is a place
/// with a line for itself.
fn incoming(
    state: &EditorState,
    text: &str,
    html: &str,
    row: bool,
    alone: bool,
    indent: usize,
) -> Option<Incoming> {
    let selection = state.selection();
    let plain = || plain(state, text).map(Incoming::Text);
    if selection.resolved_from().parent().ty().spec().code {
        return (!text.is_empty()).then(|| Incoming::Text(lines(text)));
    }
    let cell = !row && (in_cell(selection.resolved_from()) || in_cell(selection.resolved_to()));
    if let Some(own) = stamped(html) {
        // Beside other text a heading is only its text.
        let own = match edit::heading_text(&own) {
            Some(text) if !alone => text.to_owned(),
            _ => own,
        };
        return (!own.is_empty() && !(cell && own.contains('\n'))).then(|| Incoming::Blocks(own));
    }
    // Rows and lines have no place in one cell.
    if cell && text.contains(['\t', '\r', '\n']) {
        return None;
    }
    if html.is_empty() {
        return plain();
    }
    match quiet_clipboard::external(text, html, indent)? {
        quiet_clipboard::External::Restated => plain(),
        quiet_clipboard::External::Line(markdown) => Some(Incoming::Blocks(markdown)),
        quiet_clipboard::External::Blocks(markdown) if !cell => Some(Incoming::Blocks(markdown)),
        quiet_clipboard::External::Blocks(_) => None,
    }
}

fn plain(state: &EditorState, text: &str) -> Option<String> {
    if let Some(link) = lone_link(state, text) {
        // Over selected text the address becomes the link of that text.
        return state.selection().empty().then_some(link);
    }
    (!text.is_empty()).then(|| lines(text))
}

/// One web address becomes a link that shows it.
fn lone_link(state: &EditorState, text: &str) -> Option<String> {
    let (scheme, _) = text.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || text.chars().any(char::is_whitespace)
        || !link::find_links(text, "https", &[])
            .iter()
            .any(|link| link.value == text && link.href == text)
        || !link::is_allowed_uri(text, &[])
        || link::link_options(state)
            .is_some_and(|options| !options.allows(text) || !options.auto_links(text))
    {
        return None;
    }
    let mut attrs = Attrs::new();
    attrs.insert("href".into(), text.into());
    let mark = state.schema().mark_type("link")?.create(Some(attrs)).ok()?;
    let node = Fragment::from(vec![state.schema().text(text, vec![mark])]);
    let format = MarkdownFormat::default();
    let written = format.serialize_fragment(&node);
    let read = format.parse_fragment(state.schema(), &written).ok()?;
    Some(match read.children() {
        [paragraph] if *paragraph.content() == node => written,
        // Escaped characters would show in the address.
        _ if !text.contains(['<', '>']) => format!("<{text}>"),
        _ => return None,
    })
}
