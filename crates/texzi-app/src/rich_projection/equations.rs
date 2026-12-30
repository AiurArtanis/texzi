//! An equation owns one exact Markdown token. Its field can publish only a
//! replacement that reimports to the intended object with every neighbour intact.
use super::{Projection, SourceEdit};
use markdown::mdast;
use nsh_base::rich_editor::{
    extensions::Extension,
    model::{
        AttrSpec, Attrs, DomOutputSpec, Fragment, Mark, Node, NodeSpec, ParseRule, Schema,
        TextRender,
    },
    state::{EditorState, NodeSelection, Transaction, TransactionOrigin},
};
use quiet_core::{
    docxml::to_inline,
    editor::core::{Core, EQUATION, Pos},
    model::{Block, BlockKind, Document, InlineKind, Marks, RichText},
};
use serde_json::{Value, json};
use std::ops::Range;

#[cfg(test)]
mod display_tests;

pub(crate) const NODE: &str = "quietEquation";
pub(crate) const DISPLAY_EQUATION_ACTION_HEIGHT: f32 = 20.0;
pub(crate) const META: &str = "texzi.quiet.equation.field";
pub(crate) const TYPED: &str = "texzi.quiet.equation.typed";
const UNSAFE: &str = "此 LaTeX 无法按原公式边界保真写入，已保留原文";

pub(super) fn extension() -> Extension {
    Extension::node(NODE, |_| {
        let mut spec = NodeSpec::default();
        spec.group = Some("inline".into());
        spec.inline = true;
        spec.atom = true;
        for attr in ["source", "latex", "display"] {
            let mut data = AttrSpec::default();
            data.rendered = false;
            spec.attrs.push((attr.into(), data));
        }
        const SOURCE: &str = "data-texzi-equation";
        const LATEX: &str = "data-texzi-latex";
        const DISPLAY: &str = "data-texzi-display";
        spec.to_dom = Some(
            DomOutputSpec::tag("span")
                .attr_of(SOURCE, "source")
                .attr_of(LATEX, "latex")
                .attr_of(DISPLAY, "display")
                .child(DomOutputSpec::AttrText("source".into())),
        );
        spec.parse_dom.push(
            ParseRule::tag(format!("span[{SOURCE}]")).with_get_attrs(|input| {
                let el = input.element()?;
                let source = el.attr(SOURCE)?;
                let latex = el.attr(LATEX)?;
                let display = matches!(el.attr(DISPLAY), Some("true" | ""));
                body_range(source, latex, display)?;
                Some(Attrs::from([
                    ("source".into(), source.into()),
                    ("latex".into(), latex.into()),
                    ("display".into(), display.into()),
                ]))
            }),
        );
        spec.render_text = Some(TextRender::new(|n| latex(n).to_owned()));
        spec.display_text = Some(TextRender::new(display_latex));
        spec.extra.insert(
            "standaloneActionSpace".into(),
            json!({ "attribute": "display", "height": DISPLAY_EQUATION_ACTION_HEIGHT }),
        );
        spec
    })
}

fn latex(node: &Node) -> &str {
    node.attrs()
        .get("latex")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn display_latex(node: &Node) -> String {
    let normalized = latex(node);
    let raw = node.attrs().get("source").and_then(Value::as_str);
    // Markdown import intentionally folds doubled escapes into the editor's
    // LaTeX value. The presentation must still distinguish authored `\\times`.
    let authored = raw
        .filter(|raw| raw.len() <= 4096)
        .and_then(|raw| {
            let display = node.attrs().get("display")?.as_bool()?;
            Some(&raw[body_range(raw, normalized, display)?])
        })
        .unwrap_or(normalized);
    nsh_base::text_view::formula_preview(authored)
}

pub(crate) fn node(
    schema: &Schema,
    raw: &str,
    latex: &str,
    display: bool,
    marks: &[Mark],
) -> Option<Node> {
    let attrs = Attrs::from([
        ("source".into(), raw.into()),
        ("latex".into(), latex.into()),
        ("display".into(), display.into()),
    ]);
    schema
        .node(NODE, Some(attrs), Fragment::empty(), marks.to_vec())
        .ok()
}

pub(super) fn display(schema: &Schema, raw: &str, math: &mdast::Math) -> Option<Node> {
    let latex = quiet_core::paste::markdown_equation_source(&math.value);
    if math.meta.is_some() || body_range(raw, &latex, true).is_none() {
        return None;
    }
    display_node(schema, raw, &latex)
}

pub(super) fn standalone_display(schema: &Schema, raw: &str, ast: &mdast::Node) -> Option<Node> {
    let mdast::Node::Paragraph(p) = ast else {
        return None;
    };
    let (mdast::Node::InlineMath(math), rest) = p.children.split_first()? else {
        return None;
    };
    // Blanks behind the closing pair are the line's, not the formula's.
    if !rest.iter().all(
        |node| matches!(node, mdast::Node::Text(text) if text.value.trim_matches([' ', '\t']).is_empty()),
    ) {
        return None;
    }
    let raw = raw.trim_end_matches([' ', '\t']);
    if !raw.starts_with("$$") || raw.starts_with("$$$") || !raw.ends_with("$$") {
        return None;
    }
    let latex = quiet_core::paste::markdown_equation_source(&math.value);
    body_range(raw, &latex, true)?;
    display_node(schema, raw, &latex)
}
fn display_node(schema: &Schema, raw: &str, latex: &str) -> Option<Node> {
    let atom = node(schema, raw, latex, true, &[])?;
    let para = schema
        .node(
            "paragraph",
            Some(Attrs::from([("textAlign".into(), "center".into())])),
            Fragment::from(vec![atom]),
            vec![],
        )
        .ok()?;
    super::root(schema, vec![para]).ok()
}

pub(super) fn inline_latex(source: &str, math: &mdast::InlineMath) -> Option<String> {
    let pos = math.position.as_ref()?;
    let raw = source.get(pos.start.offset..pos.end.offset)?;
    // One surrounding scalar on either side is sufficient for Quiet's
    // Markdown word/currency boundaries. Never parse another paragraph.
    let left = source[..pos.start.offset]
        .chars()
        .next_back()
        .filter(|c| *c != '\n');
    let right = source[pos.end.offset..]
        .chars()
        .next()
        .filter(|c| *c != '\n');
    let probe = left
        .into_iter()
        .chain(raw.chars())
        .chain(right)
        .collect::<String>();
    let parsed = quiet_core::paste::md_inline(&probe);
    if let Some(latex) = parsed
        .runs
        .iter()
        .find_map(|r| r.marks.inline.as_ref()?.equation())
    {
        return Some(latex.to_owned());
    }
    // Keep GFM's explicitly space-padded double-dollar spelling roundtrippable.
    (raw.starts_with("$$ ") && raw.ends_with(" $$") && !math.value.trim().is_empty())
        .then(|| quiet_core::paste::markdown_equation_source(&math.value))
}

fn body_range(raw: &str, old: &str, display: bool) -> Option<Range<usize>> {
    let matches =
        |body: &str| body == old || quiet_core::paste::markdown_equation_source(body) == old;
    if display && raw.contains('\n') {
        let first = raw.find('\n')?;
        let last = raw.rfind('\n')?;
        let open = raw[..first].trim();
        let close = raw[last + 1..].trim();
        if first == last
            || open.len() < 2
            || !open.bytes().all(|b| b == b'$')
            || close.len() < open.len()
            || !close.bytes().all(|b| b == b'$')
        {
            return None;
        }
        return matches(raw.get(first + 1..last)?).then_some(first + 1..last);
    }
    let n = raw.bytes().take_while(|b| *b == b'$').count();
    let stop = raw.len().checked_sub(n)?;
    if n == 0 || raw.as_bytes().get(stop..)? != &raw.as_bytes()[..n] {
        return None;
    }
    let inner = raw.get(n..stop)?;
    if matches(inner) {
        return Some(n..stop);
    }
    let padding = |c| matches!(c, ' ' | '\n');
    let middle = inner.strip_prefix(padding)?.strip_suffix(padding)?;
    matches(middle).then_some(n + 1..stop - 1)
}

/// Quiet accepts a doubled backslash before an ASCII command. Preserve the
/// author's spelling of all unchanged characters in a field update.
fn source_offset(raw: &str, old: &str, semantic: usize) -> Option<usize> {
    if raw == old {
        return old.is_char_boundary(semantic).then_some(semantic);
    }
    let (mut r, mut s) = (0, 0);
    while s < semantic {
        if raw.get(r..)?.starts_with("\\\\")
            && raw
                .as_bytes()
                .get(r + 2)
                .is_some_and(u8::is_ascii_alphabetic)
        {
            r += 1
        }
        let c = raw.get(r..)?.chars().next()?;
        if old.get(s..)?.chars().next()? != c {
            return None;
        }
        r += c.len_utf8();
        s += c.len_utf8();
    }
    (s == semantic).then_some(r)
}

#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub(crate) pos: usize,
    pub(crate) source: Range<usize>,
    pub(crate) latex: String,
    pub(crate) display: bool,
}

impl Projection {
    pub(crate) fn equation_at(&self, pos: usize) -> Option<Target> {
        let atom = self.doc.node_at(pos)?;
        if atom.ty().name() != NODE {
            return None;
        }
        let mut base = 0;
        for block in &self.blocks {
            let end = base + block.node.node_size();
            if pos < end {
                let unit = block.text_map.unit_at(pos - base)?;
                if unit.rich.start + base != pos || unit.rich.len() != 1 {
                    return None;
                }
                let raw = self.source.get(unit.source.clone())?;
                if atom.attrs().get("source")?.as_str()? != raw {
                    return None;
                }
                return Some(Target {
                    pos,
                    source: unit.source.clone(),
                    latex: atom.attrs().get("latex")?.as_str()?.to_owned(),
                    display: atom.attrs().get("display")?.as_bool()?,
                });
            }
            base = end;
        }
        None
    }
}

fn updated_tex(old: &str, requested: &str) -> Option<String> {
    let mut rich = RichText::default();
    rich.push(
        EQUATION,
        Marks {
            inline: Some(to_inline(InlineKind::Equation(old.into()))),
            ..Default::default()
        },
    );
    let block = Block::new(BlockKind::Text, rich);
    let p = Pos::new(block.id, 0);
    let mut core = Core::new(Document {
        blocks: vec![block],
        ..Default::default()
    });
    core.set_equation_source(p, requested);
    core.equation_source(p)
}

fn owned_edit(
    p: &Projection,
    target: &Target,
    latex: &str,
) -> Result<(SourceEdit, String), String> {
    let raw = p.source.get(target.source.clone()).ok_or(UNSAFE)?;
    let body = body_range(raw, &target.latex, target.display).ok_or(UNSAFE)?;
    if !target.display && latex.contains(['\n', '\r']) || latex.contains('\r') || latex.is_empty() {
        return Err(UNSAFE.into());
    }
    if target.display && !raw.contains('\n') && latex.contains('\n') {
        let mut new_raw = raw.to_owned();
        let expansion = format!("\n{latex}\n");
        new_raw.replace_range(body.clone(), &expansion);
        return Ok((
            (
                target.source.start + body.start..target.source.start + body.end,
                expansion,
            ),
            new_raw,
        ));
    }
    let old = &target.latex;
    // Preserve unchanged runs, particularly Store-owned mixed end-of-line
    // provenance when the field shows a multiline expression.
    let prefix = old
        .chars()
        .zip(latex.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(latex[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let text = &raw[body.clone()];
    let start = body.start + source_offset(text, old, prefix).ok_or(UNSAFE)?;
    let end = body.start + source_offset(text, old, old.len() - suffix).ok_or(UNSAFE)?;
    let replace = &latex[prefix..latex.len() - suffix];
    let mut new_raw = raw.to_owned();
    new_raw.replace_range(start..end, replace);
    Ok((
        (
            target.source.start + start..target.source.start + end,
            replace.into(),
        ),
        new_raw,
    ))
}

pub(crate) fn transaction(
    state: &EditorState,
    p: &Projection,
    target: &Target,
    requested: &str,
) -> Result<Transaction, String> {
    let latex = updated_tex(&target.latex, requested).ok_or(UNSAFE)?;
    let mut tr = state.tr();
    if latex == target.latex {
        return Ok(tr);
    }
    let (_, raw) = owned_edit(p, target, &latex)?;
    let old = p.doc.node_at(target.pos).ok_or(UNSAFE)?;
    let new = node(state.schema(), &raw, &latex, target.display, old.marks()).ok_or(UNSAFE)?;
    tr.replace_with(target.pos, target.pos + 1, Fragment::from(vec![new]))
        .map_err(super::message)?;
    tr.set_selection(NodeSelection::create(tr.doc(), target.pos));
    tr.set_meta(META, json!([target.pos, latex]));
    tr.set_origin(TransactionOrigin::User);
    Ok(tr)
}

// Both the edit planner and the independently derived grant must bind to the
// same old spelling. Borrow the payload so deriving a scope does not clone it.
pub(crate) fn typed_source<'a>(
    p: &Projection,
    tr: &'a Transaction,
) -> Option<Result<(Range<usize>, &'a str), String>> {
    let meta = tr.get_meta(TYPED)?;
    Some((|| {
        let (range, expected, text): (Range<usize>, &str, &str) =
            serde::Deserialize::deserialize(meta).map_err(super::message)?;
        if p.source.get(range.clone()) != Some(expected) {
            return Err(UNSAFE.into());
        }
        Ok((range, text))
    })())
}

pub(super) fn verify(
    p: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if let Some(payload) = trs.iter().find_map(|tr| typed_source(p, tr)) {
        let (range, text) = payload?;
        let mut source = p.source.clone();
        source.replace_range(range.clone(), text);
        let result = Projection::parse_live(next, source)?;
        if &result.doc != next {
            return Err(UNSAFE.into());
        }
        return Ok(Some(((range, text.to_owned()), result)));
    }
    let mut metas = trs.iter().filter_map(|t| t.get_meta(META));
    let Some(meta) = metas.next() else {
        return Ok(None);
    };
    let (pos, latex): (usize, String) =
        serde_json::from_value(meta.clone()).map_err(super::message)?;
    let t = p.equation_at(pos).ok_or(UNSAFE)?;
    if metas.next().is_some() {
        return Err(UNSAFE.into());
    }
    let (edit, _) = owned_edit(p, &t, &latex)?;
    let mut source = p.source.clone();
    source.replace_range(edit.0.clone(), &edit.1);
    let result = Projection::parse_live(next, source)?;
    if &result.doc != next {
        return Err(UNSAFE.into());
    }
    Ok(Some((edit, result)))
}
