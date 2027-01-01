//! A paste as source: the clipboard's Markdown goes in at the caret the way it
//! is spelled, and everything around it stays. Table matrices, native slices
//! and other targets without a plain place in the source keep their own ways.
use super::{
    EditorState, Projection, RichOwner,
    live::{NOTHING_HERE, beside_object, ordinary_spelling},
    prepared::Unfinished,
    quiet_clipboard,
    structure::moved_notes,
};
use crate::rich_projection::focus::Place;
use nsh_base::rich_editor::{
    extensions::link,
    formats::MarkdownFormat,
    model::{Attrs, Fragment, ResolvedPos, Schema},
    tables::CellSelection,
};
use std::ops::Range;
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
        self.expect_bars(text);
        let pasted = self.paste_letters(&lines(text));
        self.offer_row_of_paste();
        self.settle();
        pasted
    }

    fn paste_letters(&self, text: &str) -> bool {
        let Some(place) = self.projection.borrow().focused().map(|f| f.place.clone()) else {
            return self.session.paste_text(text);
        };
        let state = self.session.state();
        let lines = match &place {
            Place::Leaf { lines, .. } | Place::Row { lines } => lines.as_slice(),
            Place::Blank { line } => std::slice::from_ref(line),
        };
        let kind = match &place {
            Place::Leaf { kind, .. } => Some(*kind),
            _ => None,
        };
        // A spreadsheet puts a line break behind a cell.
        let cell = kind == Some(Kind::Table);
        let text = match text.strip_suffix('\n') {
            Some(one) if cell && !one.is_empty() => one,
            _ => text,
        };
        if cell && text.contains('\n') {
            return self.paste_natively(text);
        }
        if matches!(kind, Some(Kind::Code { .. })) || matches!(place, Place::Row { .. }) {
            let incoming = Incoming::Text(text.to_owned());
            return self.write_paste(|_, _, _| Some(incoming)) || self.paste_natively(text);
        }
        // What is in a block that only shows as it is written is not read.
        let written = kind == Some(Kind::Html);
        let around = {
            let p = self.projection.borrow();
            let selection = state.selection();
            let at = p.source_position(selection.from());
            let end = p.source_position(selection.to());
            let holds =
                |line: &Range<usize>| at.is_some_and(|at| line.start <= at && at <= line.end);
            let line = lines.iter().position(holds);
            Around {
                before: line
                    .zip(at)
                    .map_or("", |(i, at)| &p.source[lines[i].start..at])
                    .to_owned(),
                opens: !written && line.is_none_or(|i| i == 0),
                after: end.and_then(|at| p.source[at..].chars().next()),
            }
        };
        // With no more escapes than it needs, with all of them, and as it is, for
        // code between words. The first that reads like the text is right. In
        // shown markup, and in such a block, nothing has to read like it.
        let markup = written || self.in_markup(&state);
        let ways = match markup {
            true => [Escapes::None, Escapes::Needed, Escapes::All],
            false => [Escapes::Needed, Escapes::All, Escapes::None],
        };
        // Behind a dash or a number a blank makes an item of the line, and some
        // in front of it make code. There the first one is written as an entity.
        let blank = !written && text.starts_with([' ', '\t']);
        let ways = ways.into_iter().flat_map(|escapes| {
            let firm = blank && escapes != Escapes::None;
            [(escapes, false)]
                .into_iter()
                .chain(firm.then_some((escapes, true)))
        });
        let done = ways.into_iter().any(|(escapes, firm)| {
            let reads = !(written || markup && escapes == Escapes::None);
            let incoming = Incoming::Letters {
                spelled: spelled_lines(state.schema(), text, &around, escapes, firm),
                text: reads.then(|| text.to_owned()),
            };
            self.write_paste(|_, _, _| Some(incoming))
        });
        done || cell && self.refused_by_cell(text) || self.paste_natively(text)
    }

    /// Whether the cell at the caret has no place for a text, whoever writes it.
    /// The reader hears of that, and can go on in the source of the row.
    fn refused_by_cell(&self, text: &str) -> bool {
        let current = self.current().map(|current| current.selections.ranges);
        let Some(&[(anchor, head)]) = current.as_deref() else {
            return false;
        };
        let plan = self.in_cell(Caret { anchor, head }.range(), text);
        plan.is_err_and(|reason| {
            self.status.set(reason.into());
            true
        })
    }

    /// The Store was not asked. What the ordinary display can do, and what it
    /// says, if its caret stands at the same place.
    fn paste_natively(&self, text: &str) -> bool {
        self.finishing(|| {
            let stands = self.plain_in_place().and_then(|()| {
                let now = self.current().map(|current| current.selections);
                let same = now.is_some_and(|now| self.shows(&self.session.state(), &now));
                same.then_some(()).ok_or(NOTHING_HERE.into())
            });
            match stands {
                Ok(()) => self.session.paste_text(text),
                Err(reason) => {
                    self.status.set(reason);
                    true
                }
            }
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
        let (Incoming::Text(markdown)
        | Incoming::Blocks(markdown)
        | Incoming::Letters {
            spelled: markdown, ..
        }) = &incoming;
        if row {
            let text = markdown.strip_suffix('\n').unwrap_or(markdown);
            let covered = caret.range();
            if text.contains('\n') || self.projection.borrow().source[covered].contains('\n') {
                self.status
                    .set(crate::i18n::text("table.rowSourceTakesOneLine").into());
                return true;
            }
            let plan = over_selected(caret, text);
            if let Err(error) = self.commit_plan(&current, plan, InputKind::Paste) {
                self.status.set(error.into());
            }
            return true;
        }
        let paste = match &incoming {
            Incoming::Text(_) => edit::paste,
            Incoming::Blocks(_) => edit::paste_blocks,
            Incoming::Letters { .. } => edit::paste_letters,
        };
        let blocks = matches!(incoming, Incoming::Blocks(_));
        let outcome = if !blocks && !markdown.contains('\n') && self.in_open_line(caret) {
            Ok(Outcome::Edit(Plan {
                caret: Caret::at(head + markdown.len()),
                edits: vec![(head..head, markdown.clone())],
            }))
        } else {
            paste(&self.projection.borrow().source, caret, markdown)
        };
        let (letters, reads) = match &incoming {
            Incoming::Letters { text, .. } => (true, text.as_deref()),
            _ => (false, None),
        };
        // One line goes in as if it was typed. A rule, a fence and the line below
        // a heading are text while they show, and an empty line is a place.
        let outcome = match outcome {
            // Characters would make another block of a text here, and most of all
            // their blanks. They have two other places: a line without any text,
            // and a block that shows as it is written, as long as it does.
            Err(Decline::NotMine) if letters && !markdown.contains('\n') => {
                let p = self.projection.borrow();
                match p.focused().map(|focus| &focus.place) {
                    Some(Place::Blank { .. })
                        if caret.empty() && !markdown.starts_with([' ', '\t']) =>
                    {
                        edit::type_on_blank(&p.source, head, markdown)
                    }
                    Some(Place::Leaf {
                        kind: Kind::Html, ..
                    }) => {
                        let plan = over_selected(caret, markdown);
                        let new = caret.range().start..plan.caret.head;
                        let next = self.followed(&plan);
                        next.filter(|next| next.shows_as_written(&new))
                            .map(|_| Outcome::Edit(plan))
                            .ok_or(Decline::NotMine)
                    }
                    _ => Err(Decline::NotMine),
                }
            }
            Err(Decline::NotMine) if !markdown.contains('\n') => {
                let p = self.projection.borrow();
                match p.focused().map(|focus| &focus.place) {
                    // What one cell cannot hold is for the source of its row, and
                    // for nobody else.
                    Some(Place::Leaf {
                        kind: Kind::Table, ..
                    }) => {
                        let plan = self.in_cell(caret.range(), markdown);
                        plan.map(Outcome::Edit).map_err(Decline::Refused)
                    }
                    None if self.live_source() && beside_object(&state) == Some(Kind::Table) => {
                        let plan = self.in_cell(caret.range(), markdown);
                        plan.map(Outcome::Edit).map_err(Decline::Refused)
                    }
                    Some(Place::Leaf { .. }) => Ok(Outcome::Edit(over_selected(caret, markdown))),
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
        if reads.is_some_and(|text| !self.writes_letters(&plan, caret, text)) {
            return false;
        }
        let bars = reads.unwrap_or(markdown);
        if edit::cell::escape_bars("", bars) == bars {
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

    /// How the text reads after a plan.
    fn followed(&self, plan: &Plan) -> Option<Projection> {
        let p = self.projection.borrow();
        let notes = moved_notes(&p.literal_footnotes, &plan.edits);
        p.follow(plan.apply(&p.source), notes, None).ok()
    }

    /// Whether all characters of a pasted text are text where a plan puts them.
    /// What is beside them can make markup of them, and they of that.
    fn writes_letters(&self, plan: &Plan, over: Caret, text: &str) -> bool {
        // Unknown syntax shows all that is written, and is no text.
        let next = self.followed(plan);
        let Some(next) = next.filter(|next| !next.is_opaque_at(plan.caret.head)) else {
            return false;
        };
        // A bar that the row needs in front of the text moves it.
        let front = over.range().start;
        let added = plan.edits.iter().filter(|(range, _)| range.end < front);
        let start = added.fold(front, |at, (range, text)| at + text.len() - range.len());
        let shown = next.text_of(&(start..plan.caret.head));
        let letters = text.chars().filter(|ch| !ch.is_whitespace());
        shown.chars().filter(|ch| !ch.is_whitespace()).eq(letters)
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
    /// Text that makes no blocks, and what it has to read like at its place.
    Letters {
        spelled: String,
        text: Option<String>,
    },
}

/// A text for what is selected, as it is, with the caret behind it.
fn over_selected(caret: Caret, text: &str) -> Plan {
    let range = caret.range();
    Plan {
        caret: Caret::at(range.start + text.len()),
        edits: vec![(range, text.to_owned())],
    }
}

/// What is beside a pasted text.
struct Around {
    /// What the line of the caret has in front of it.
    before: String,
    /// That line is the first one of its paragraph.
    opens: bool,
    after: Option<char>,
}

/// Which characters of a pasted text are written with a backslash.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Escapes {
    Needed,
    All,
    None,
}

/// Lines of text as Markdown that reads like them: a paragraph for each, as in
/// the ordinary display, and an empty line for an empty one. Blanks stay as they
/// are, but for the first one if that has to be `firm`.
fn spelled_lines(
    schema: &Schema,
    text: &str,
    around: &Around,
    escapes: Escapes,
    firm: bool,
) -> String {
    const BLANKS: [char; 2] = [' ', '\t'];
    if escapes == Escapes::None {
        return text.to_owned();
    }
    let all = |text: &str| -> String {
        let escaped = text.chars().flat_map(|ch| {
            let slash = ch.is_ascii_punctuation().then_some('\\');
            slash.into_iter().chain([ch])
        });
        escaped.collect()
    };
    let spell = |text: &str| match escapes {
        Escapes::All => all(text),
        _ => ordinary_spelling(schema, text, &[]).0,
    };
    let count = text.matches('\n').count();
    let lines = text.split('\n').enumerate().map(|(i, line)| {
        let (before, opens) = match i {
            0 => (around.before.as_str(), around.opens),
            _ => ("", true),
        };
        let words = line.trim_matches(BLANKS);
        let front = line.len() - line.trim_start_matches(BLANKS).len();
        let (front, behind) = line.split_at(front);
        let behind = &behind[words.len()..];
        // Four columns in front of a paragraph make code of it.
        let wide = opens
            && !words.is_empty()
            && before.trim_matches(BLANKS).is_empty()
            && (front.contains('\t') || before.len() + front.len() > 3);
        let blanks = match front.chars().next().filter(|_| wide || firm && i == 0) {
            Some('\t') => format!("&#9;{}", &front[1..]),
            Some(_) => format!("&#32;{}", &front[1..]),
            None => front.to_owned(),
        };
        if words.is_empty() {
            return blanks;
        }
        let (beside, last) = (!before.trim_matches(BLANKS).is_empty(), i == count);
        let mut words = if escapes == Escapes::All {
            spell(words)
        } else if beside {
            // Less has to be escaped there than at the start of a line. What a
            // star means depends on the character in front of it.
            let like = match before.chars().next_back().filter(|_| front.is_empty()) {
                Some(ch) if ch.is_alphanumeric() => "a",
                Some(ch) if !ch.is_whitespace() => "a,",
                _ => "a ",
            };
            let line = spell(&format!("{like}{words}"));
            line.strip_prefix(like)
                .map_or_else(|| all(words), str::to_owned)
        } else if words.bytes().all(|byte| byte == b'=') {
            // It would underline what is above.
            format!("\\{words}")
        } else {
            spell(words)
        };
        // One backslash at the end is what it is, unless it finds something.
        let slashes = words.len() - words.trim_end_matches('\\').len();
        let found = around.after.filter(|_| last && behind.is_empty());
        let finds = found.is_some_and(|ch| ch == '\n' || ch.is_ascii_punctuation());
        if finds && slashes % 2 == 1 {
            words.push('\\');
        }
        [&blanks, &words, behind].concat()
    });
    lines.collect::<Vec<_>>().join("\n\n")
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
