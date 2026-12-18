//! A rich selection is a view on the native Store ranges. Keep the primary
//! range first for NSH, but retain source order and direction for history.
use super::{ExternalSelections, Projection, RichOwner, owner};
use nsh_base::rich_editor::{
    model::{Node, ResolvedPos},
    state::{
        ClickEvent, CustomBookmark, CustomSelection, EditorState, KeyEvent, Plugin, PluginSpec,
        Selection, SelectionBookmark, SelectionRange, TextSelection, Transaction,
        TransactionOrigin,
    },
    transform::Mappable,
};
use serde_json::{Value, json};
use std::{ops::Range, sync::Arc};

mod edit;
pub(super) use edit::prepare;
const INTENT: &str = "texziMultiText";
type Pair = (usize, usize);

fn unmapped() -> &'static str {
    match crate::i18n::current() {
        crate::i18n::Language::Chinese => "多光标中有位置不能安全编辑，所有位置均未写入",
        crate::i18n::Language::English => {
            crate::i18n::text("richCommand.cannotMapThisChangeToOriginalUnchanged")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Positions {
    pairs: Vec<Pair>,
    primary: usize,
}
impl Positions {
    fn primary(&self) -> Pair {
        self.pairs[self.primary]
    }
    fn mapped(&self, m: &dyn Mappable) -> Self {
        Self {
            pairs: self
                .pairs
                .iter()
                .map(|&(a, h)| (m.map(a, 1), m.map(h, 1)))
                .collect(),
            primary: self.primary,
        }
    }
    fn resolve_in(&self, doc: &Node) -> Option<Selection> {
        let &(a, h) = self.pairs.get(self.primary)?;
        if self.pairs.len() == 1 {
            return Some(TextSelection::create(doc, a, Some(h)));
        }
        let mut ranges = Vec::with_capacity(self.pairs.len());
        for &(a, h) in &self.pairs {
            let start = doc.resolve(a.min(h)).ok()?;
            let end = doc.resolve(a.max(h)).ok()?;
            if !start.parent().is_textblock() || !end.parent().is_textblock() {
                return None;
            }
            ranges.push(SelectionRange::new(start, end));
        }
        ranges.swap(0, self.primary);
        Some(Selection::custom(Arc::new(Multi {
            positions: self.clone(),
            ranges,
        })))
    }
    fn external(&self, p: &Projection) -> Option<ExternalSelections> {
        let point = |pos| {
            let byte = p.source_position(pos)?;
            (p.rich_position(byte) == Some(pos)).then_some(byte)
        };
        Some(ExternalSelections {
            primary: self.primary,
            ranges: self
                .pairs
                .iter()
                .map(|&(a, h)| Some((point(a)?, point(h)?)))
                .collect::<Option<_>>()?,
        })
    }
}
impl CustomBookmark for Positions {
    fn map(&self, mapping: &dyn Mappable) -> SelectionBookmark {
        SelectionBookmark::Custom(Arc::new(self.mapped(mapping)))
    }
    fn resolve(&self, doc: &Node) -> Selection {
        self.resolve_in(doc)
            .unwrap_or_else(|| Selection::at_start(doc))
    }
}

#[derive(Debug)]
pub(super) struct Multi {
    positions: Positions,
    ranges: Vec<SelectionRange>,
}

impl CustomSelection for Multi {
    fn json_id(&self) -> &str {
        "texziMultiText"
    }
    fn anchor(&self) -> &ResolvedPos {
        let r = &self.ranges[0];
        if self.positions.primary().0 == r.from.pos {
            &r.from
        } else {
            &r.to
        }
    }
    fn head(&self) -> &ResolvedPos {
        let r = &self.ranges[0];
        if self.positions.primary().1 == r.from.pos {
            &r.from
        } else {
            &r.to
        }
    }
    fn ranges(&self) -> &[SelectionRange] {
        &self.ranges
    }
    fn draw_text_ranges(&self) -> bool {
        true
    }
    fn map(&self, doc: &Node, mapping: &dyn Mappable) -> Selection {
        self.positions.mapped(mapping).resolve(doc)
    }
    fn eq(&self, other: &Selection) -> bool {
        other
            .as_custom::<Self>()
            .is_some_and(|s| s.positions == self.positions)
    }
    fn to_json(&self) -> Value {
        json!({"type":self.json_id(),"ranges":self.positions.pairs,"primary":self.positions.primary})
    }
    fn bookmark(&self) -> SelectionBookmark {
        SelectionBookmark::Custom(Arc::new(self.positions.clone()))
    }
}

impl Multi {
    pub(super) fn external(&self, p: &Projection) -> Option<ExternalSelections> {
        self.positions.external(p)
    }
}
pub(super) fn restore(p: &Projection, s: &ExternalSelections) -> Option<Selection> {
    if s.ranges.len() < 2 {
        return None;
    }
    let positions = Positions {
        primary: s.primary,
        pairs: s
            .ranges
            .iter()
            .map(|&(a, h)| Some((p.rich_position(a)?, p.rich_position(h)?)))
            .collect::<Option<_>>()?,
    };
    if &positions.external(p)? != s {
        return None;
    }
    positions.resolve_in(&p.doc)
}

struct MultiInput(u64);
pub(super) fn plugin(id: u64) -> Plugin {
    Arc::new(MultiInput(id))
}

impl MultiInput {
    fn add_point(
        &self,
        o: &RichOwner,
        state: &EditorState,
        pos: usize,
        extend: bool,
    ) -> Option<Selection> {
        let p = o.projection.borrow();
        if &p.doc != state.doc() || !state.doc().resolve(pos).ok()?.parent().is_textblock() {
            return None;
        }
        let sel = state.selection();
        let mut positions = if let Some(m) = sel.as_custom::<Multi>() {
            m.positions.clone()
        } else {
            sel.as_text()?;
            Positions {
                pairs: vec![(sel.anchor(), sel.head())],
                primary: 0,
            }
        };
        if extend {
            positions.pairs[positions.primary].1 = pos;
        } else {
            positions.primary = positions.pairs.len();
            positions.pairs.push((pos, pos));
        }
        let new = o
            .native
            .normalized_text_selection(positions.external(&p)?)
            .ok()?;
        if let [(a, h)] = new.ranges.as_slice() {
            return Some(TextSelection::create(
                &p.doc,
                p.rich_position(*a)?,
                Some(p.rich_position(*h)?),
            ));
        }
        restore(&p, &new)
    }

    fn submit(
        &self,
        state: &EditorState,
        dispatch: &mut dyn FnMut(Transaction),
        text: &str,
        action: &str,
    ) {
        let Some(o) = owner(self.0) else { return };
        if !o.session.is_editable() {
            return;
        }
        match edit::transaction(state, text, action) {
            Some(tr) => dispatch(tr),
            None => o.status.set(unmapped().into()),
        }
    }
}

impl PluginSpec for MultiInput {
    fn handle_click(
        &self,
        state: &EditorState,
        pos: usize,
        event: &ClickEvent,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if !event.alt
            || event.ctrl
            || event.mod_key
            || event.meta
            || event.read_only
            || event.button != 0
        {
            return false;
        }
        let Some(o) = owner(self.0) else { return false };
        if !o.session.is_editable() || o.session.composing() || o.native.is_composing() {
            return true;
        }
        if let Some(sel) = self.add_point(&o, state, pos, event.shift) {
            let mut tr = state.tr();
            tr.set_selection(sel).set_meta("pointer", true.into());
            dispatch(tr);
        } else {
            o.status.set(unmapped().into());
        }
        true
    }

    fn handle_text_input(
        &self,
        state: &EditorState,
        _from: usize,
        _to: usize,
        text: &str,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        if state.selection().as_custom::<Multi>().is_none() {
            return false;
        }
        self.submit(state, dispatch, text, "replace");
        true
    }

    fn handle_key_down(
        &self,
        state: &EditorState,
        key: &KeyEvent,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        let sel = state.selection();
        if sel.as_custom::<Multi>().is_none()
            || key.ctrl
            || key.alt
            || key.meta
            || key.mod_key
            || key.shift
        {
            return false;
        }
        if owner(self.0).is_some_and(|o| o.native.is_composing() || o.session.composing()) {
            return false;
        }
        match key.key.as_str() {
            "Escape" => {
                let mut tr = state.tr();
                tr.set_selection(TextSelection::create(
                    state.doc(),
                    sel.anchor(),
                    Some(sel.head()),
                ));
                dispatch(tr);
            }
            "Delete" | "Backspace" => self.submit(state, dispatch, "", &key.key),
            _ => return false,
        }
        true
    }
}
