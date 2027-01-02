//! How the place at the caret is told from the rest: its markup in a quiet
//! ink, block markers beside the text so that it does not move, and a bar.
use super::RichOwner;
use crate::rich_projection::{
    Projection,
    focus::{Focus, Place},
    wiki_images,
};
use nsh_base::rich_editor::{
    model::Node,
    state::{Decoration, DecorationSet, EditorState, Plugin, PluginKey, PluginSpec},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ops::Range,
    sync::{Arc, Mutex},
};
use texzi_markdown::edit::tree::Kind;

const INK: &str = "text-(--comment-readable)";
const BAR: &str = "bg-(--iris-border) rounded-full";

/// Each mark makes pieces of the text, and the text engine takes the square of
/// their number. A paragraph of thousands of lines has its marks around the
/// caret, at least this many on either side.
const NEAR: usize = 128;

struct Marks {
    owner: u64,
    last: Mutex<Option<Shown>>,
}

/// The marks of one display, and which of those in the text are drawn.
struct Shown {
    display: (u64, u64),
    text: Vec<Decoration>,
    beside: Vec<Decoration>,
    near: Option<Range<usize>>,
    set: DecorationSet,
}

impl Shown {
    /// Takes the marks around the caret. False if they should be other ones, and
    /// nothing may move now.
    fn follow(&mut self, caret: usize, still: bool, doc: &Node) -> bool {
        let all = self.text.len();
        let at = self.text.partition_point(|mark| mark.from < caret) / NEAR;
        let near = match all <= 2 * NEAR {
            true => 0..all,
            false => at.saturating_sub(1) * NEAR..all.min((at + 2) * NEAR),
        };
        let same = self.near.as_ref() == Some(&near);
        if same || still && self.near.is_some() {
            return same;
        }
        let marks = self.text[near.clone()].iter().chain(&self.beside);
        self.set = DecorationSet::create(doc, marks.cloned().collect());
        self.near = Some(near);
        true
    }
}

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(Marks {
        owner,
        last: Mutex::default(),
    })
}

impl PluginSpec for Marks {
    fn key(&self) -> PluginKey {
        PluginKey::new("texzi.livePlace")
    }

    fn decorations(&self, state: &EditorState) -> Option<DecorationSet> {
        let owner = super::owner(self.owner)?;
        if !owner.live_source() || !owner.session.state().doc().ptr_eq(state.doc()) {
            return None;
        }
        let shown = owner.display_key()?;
        let mut last = self.last.lock().ok()?;
        if last.as_ref().is_none_or(|last| last.display != shown) {
            let projection = owner.projection.try_borrow().ok()?;
            let (mut text, beside) = projection
                .focused()
                .filter(|_| projection.doc == *state.doc())
                .map_or_else(Default::default, |focus| marks(&projection, focus));
            text.sort_by_key(|mark| mark.from);
            *last = Some(Shown {
                display: shown,
                text,
                beside,
                near: None,
                set: DecorationSet::empty(),
            });
        }
        let last = last.as_mut()?;
        let (caret, live) = (state.selection().head(), &owner.live);
        let there = last.follow(caret, live.pressed.get(), state.doc());
        live.marks_wait.set(!there);
        Some(last.set.clone())
    }
}

impl RichOwner {
    /// Identifies the display: the revision, and which of its displays.
    pub(super) fn display_key(&self) -> Option<(u64, u64)> {
        nsh_core::element::untracked(|| Some((self.revision.try_get()?, self.display.try_get()?)))
    }
}

fn attrs(values: &[(&str, &str)]) -> BTreeMap<String, Value> {
    values
        .iter()
        .map(|&(key, value)| (key.to_owned(), Value::from(value)))
        .collect()
}

/// The marks in the text, and those beside it.
fn marks(p: &Projection, focus: &Focus) -> (Vec<Decoration>, Vec<Decoration>) {
    let Place::Leaf { kind, .. } = &focus.place else {
        return Default::default();
    };
    let mut text: Vec<_> = focus
        .syntax
        .iter()
        .map(|range| Decoration::inline(range.start, range.end, attrs(&[("class", INK)])))
        .collect();
    if matches!(kind, Kind::Paragraph | Kind::Item) {
        line_ends(p, focus, &mut text);
    }
    if *kind == Kind::Table {
        return (text, Vec::new());
    }
    let (start, end) = (focus.text.start - 1, focus.text.end + 1);
    if matches!(kind, Kind::Code { .. } | Kind::Html) {
        // Outside of the card, which is 14 wide beside its text.
        let bar = attrs(&[("data-bar", BAR), ("data-bar-gap", "26")]);
        return (text, vec![Decoration::node(start, end, bar)]);
    }
    let mut beside = Vec::new();
    let spelled = p.source.get(focus.prefix.clone()).unwrap_or_default();
    let marker = spelled.trim_end_matches([' ', '\t']);
    let own = marker
        .rfind([' ', '\t'])
        .map_or(marker, |blank| &marker[blank + 1..]);
    let label = if own.ends_with(['#', '>']) {
        Some(own)
    } else {
        None
    };
    if let Some(at) = p.doc.resolve(start).ok()
        && at.parent().ty().name() == "listItem"
        && at.index(at.depth) == 0
        && let Some(marker) = item_marker(p, focus)
    {
        let item = at.before(at.depth);
        beside.push(Decoration::node(
            item,
            item + at.parent().node_size(),
            attrs(&[("data-marker", marker), ("data-marker-class", INK)]),
        ));
    }
    let gap = match label {
        Some(_) => "5".to_owned(),
        None => bar_gap(&p.doc, start, p, focus),
    };
    let mut bar = attrs(&[("data-bar", BAR), ("data-bar-gap", &gap)]);
    if let Some(label) = label {
        bar.extend(attrs(&[("data-label", label), ("data-label-class", INK)]));
    }
    if let Some(pictures) = pictures(p, focus) {
        bar.extend(attrs(&[("data-footer", &pictures)]));
    }
    beside.push(Decoration::node(start, end, bar));
    (text, beside)
}

/// The images that the ordinary display has in this place. Only what decides
/// the picture is in there, so that it stays while other text is typed.
fn pictures(p: &Projection, focus: &Focus) -> Option<String> {
    let mut found = Vec::new();
    let (place, doc) = (&focus.outside, p.plain_doc());
    if place.before < place.plain && place.plain <= doc.content().size() {
        let (start, end) = (place.before, place.plain);
        doc.nodes_between(start, end, &mut |node, _, _, _| {
            if node.ty().name() == "image" {
                let kept = |key: &&str| {
                    let value = node.attrs().get(*key).filter(|value| !value.is_null())?;
                    Some((key.to_string(), value.clone()))
                };
                let kept = ["src", wiki_images::SPELLING].iter().filter_map(kept);
                found.push(Value::Object(kept.collect()));
            }
            true
        });
    }
    (!found.is_empty()).then(|| Value::Array(found).to_string())
}

/// The marker of the item whose first line is in focus, as it is spelled.
fn item_marker<'a>(p: &'a Projection, focus: &Focus) -> Option<&'a str> {
    let prefix = p.source.get(focus.prefix.clone())?;
    prefix.split([' ', '\t']).rfind(|token| {
        matches!(*token, "-" | "+" | "*")
            || token
                .strip_suffix(['.', ')'])
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The bar stands left of a list marker, a check box or the plain text.
fn bar_gap(doc: &Node, start: usize, p: &Projection, focus: &Focus) -> String {
    let Ok(at) = doc.resolve(start) else {
        return "12".into();
    };
    if at.index(at.depth) > 0 {
        return "12".into();
    }
    match at.parent().ty().name() {
        "taskItem" => "28".into(),
        "listItem" => {
            // The marker's own width, its distance from the text, and air.
            let chars = item_marker(p, focus).map_or(1, str::len);
            (chars * 9 + 11).to_string()
        }
        _ => "12".into(),
    }
}

/// Line ends inside the paragraph, and the blanks in front of them.
fn line_ends(p: &Projection, focus: &Focus, marks: &mut Vec<Decoration>) {
    let text = p
        .doc
        .text_between(focus.text.start, focus.text.end, None, Some("\u{fffc}"));
    let mut at = focus.text.start;
    for line in text.split_inclusive('\n') {
        let ends = line.ends_with('\n');
        let body = line.strip_suffix('\n').unwrap_or(line);
        let units = |text: &str| text.encode_utf16().count();
        let end = at + units(body);
        let blanks = body.len() - body.trim_end_matches(' ').len();
        if blanks > 0 && blanks < body.len() {
            marks.push(Decoration::inline(
                end - blanks,
                end,
                attrs(&[("class", INK), ("data-draw", "·")]),
            ));
        }
        if ends {
            marks.push(
                Decoration::widget(end, "texzi.lineEnd", -1).with_spec(attrs(&[
                    ("class", "text-(--comment-readable) text-[12px] pl-[3px]"),
                    ("text", "↵"),
                ])),
            );
        }
        at += units(line);
    }
}
