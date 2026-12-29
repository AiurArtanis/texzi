use super::*;
use limu::{
    layout::Arial,
    scene::{
        Placed, Point,
        text::{self, Face, Span},
    },
};

pub(super) fn measure(s: &str, size: f64) -> f64 {
    text::width(&Arial, s, size, Face::REGULAR)
}

pub(super) fn badge(item: &mut Item, suffix: &str) {
    let Some(placed) = &mut item.label else {
        return;
    };
    let l = &mut placed.label;
    let (Some(last), Some(total)) = (l.lines.last_mut(), l.widths.last_mut()) else {
        return;
    };
    let width = measure(suffix, l.size);
    last.push(Span {
        text: suffix.to_owned(),
        width,
        face: Face::REGULAR,
        icon: None,
    });
    *total += width;
    let before = l.width;
    l.width = l.width.max(*total);
    placed.at.x += (l.width - before) / 2.;
    item.bounds.w += l.width - before;
}

pub(super) fn branch_key(at: Point, ordinal: usize) -> Item {
    let text = format!("S{ordinal}");
    let width = measure(&text, 11.);
    let label = text::Label {
        lines: vec![vec![Span {
            text,
            face: Face::REGULAR,
            icon: None,
            width,
        }]],
        width,
        widths: vec![width],
        size: 11.,
        line_height: 14.,
        height: 14.,
    };
    let mut key = Item::new(Kind::Text, "mindmap.branch-key");
    key.label = Some(Placed::new(label, at));
    key
}

fn resize(label: &mut Placed, size: f64) {
    let l = &mut label.label;
    if l.size <= size {
        return;
    }
    let scale = size / l.size;
    l.size = size;
    l.height *= scale;
    l.line_height *= scale;
    l.width *= scale;
    for w in &mut l.widths {
        *w *= scale;
    }
    for span in l.lines.iter_mut().flatten() {
        span.width *= scale;
    }
}

// C4Dynamic prefixes every relation with "N: ". If the author already
// supplied the same ordinal, keep the author's exact text and punctuation.
fn dynamic_number(i: &mut Item) {
    let Some(p) = i.label.as_mut() else { return };
    let l = &mut p.label;
    let Some(s) = l.lines.first_mut().and_then(|line| line.first_mut()) else {
        return;
    };
    let Some((n, rest)) = s.text.split_once(": ") else {
        return;
    };
    if !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && rest
            .strip_prefix(n)
            .is_some_and(|v| v.starts_with(". ") || v.starts_with(": "))
    {
        let skip = n.len() + 2;
        let delta = text::width(&Arial, &s.text[..skip], l.size, s.face);
        s.text.drain(..skip);
        s.width -= delta;
        l.widths[0] -= delta;
        l.width = l.widths.iter().copied().fold(0., f64::max);
    }
}

fn typography(item: &mut Item) {
    let Some(label) = &mut item.label else { return };
    let role = item.role.as_str();
    let size = match role {
        _ if role.ends_with(".title") => 15.,
        class::METHOD
        | class::ATTRIBUTE
        | c4::ELEMENT_DESCR
        | c4::ELEMENT_TYPE
        | c4::ELEMENT_TECHN
        | c4::BOUNDARY_DESCR
        | c4::BOUNDARY_TYPE
        | c4::REL_TECHN
        | sequence::NOTE
        | state::NOTE
        | class::NOTE
        | class::ANNOTATION
        | state::DESCRIPTION => 12.,
        flowchart::EDGE_LABEL
        | class::EDGE_LABEL
        | state::EDGE_LABEL
        | class::CARDINALITY
        | c4::REL_LABEL
        | sequence::MESSAGE_LABEL
        | pie::SLICE_LABEL
        | pie::LEGEND
        | journey::LEGEND => 11.5,
        gantt::TICK | journey::SCALE => 11.,
        sequence::BOX
        | flowchart::CLUSTER
        | flowchart::CLUSTER_TITLE
        | class::NAMESPACE
        | class::NAMESPACE_TITLE
        | c4::BOUNDARY_LABEL
        | gantt::SECTION_LABEL
        | state::COMPOSITE
        | journey::SECTION => 12.5,
        _ => 13.,
    };
    let old = label.label.width;
    resize(label, size);
    if matches!(role, pie::LEGEND | journey::LEGEND) {
        label.at.x -= (old - label.label.width) / 2.;
    }
}

// A class member is one measured row. Split its spans at real UTF-8
// boundaries and grow that row, including the card and its routed edges.
fn wrap_member(p: &mut Placed) -> f64 {
    let l = &mut p.label;
    if l.width <= 224. || l.lines.len() != 1 || l.lines[0].len() != 1 {
        return 0.;
    }
    let run = &l.lines[0][0];
    if run.icon.is_some() {
        return 0.;
    }
    let face = run.face;
    let mut rows = vec![];
    let mut rest = run.text.as_str();
    while !rest.is_empty() {
        let mut width = 0.;
        let mut at = 0;
        let mut natural = 0;
        for (i, c) in rest.char_indices() {
            let n = c.len_utf8();
            width += text::width(&Arial, &rest[i..i + n], l.size, face);
            if width > 224. && i > 0 {
                if natural > 0 {
                    at = natural;
                }
                break;
            }
            at = i + n;
            if " ,<>:/_-".contains(c) || ('\u{3400}'..='\u{9fff}').contains(&c) {
                natural = at;
            }
        }
        let line = &rest[..at];
        rows.push(Span {
            text: line.to_owned(),
            face,
            icon: None,
            width: text::width(&Arial, line, l.size, face),
        });
        rest = &rest[at..];
    }
    if rows.len() < 2 {
        return 0.;
    }
    let extra = l.line_height * (rows.len() - 1) as f64;
    l.widths = rows.iter().map(|r| r.width).collect();
    l.width = l.widths.iter().copied().fold(0., f64::max);
    l.height += extra;
    l.lines = rows.into_iter().map(|r| vec![r]).collect();
    extra
}

fn class_rows(scene: &mut Scene, body: &str) {
    let mut rows = Vec::new();
    for i in &mut scene.items {
        if matches!(i.role.as_str(), class::METHOD | class::ATTRIBUTE)
            && let Some(p) = &mut i.label
        {
            if let [line] = p.label.lines.as_mut_slice()
                && let [span] = line.as_mut_slice()
            {
                if let Some(owner) = &i.id {
                    generics::restore(span, body, owner);
                }
            }
            let extra = wrap_member(p);
            if extra > 0. {
                rows.push((p.at.y, extra));
            }
        }
    }
    if rows.is_empty() {
        return;
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Side-by-side classes can have rows on the same baseline.
    rows.dedup_by(|a, b| {
        if (a.0 - b.0).abs() < 0.01 {
            b.1 = b.1.max(a.1);
            true
        } else {
            false
        }
    });
    let shifted = |y: f64| {
        let mut v = y;
        for &(at, h) in &rows {
            if y < at - 0.01 {
                break;
            }
            v += if y > at + 0.01 { h } else { h / 2. };
        }
        v
    };
    let rect = |b: &mut Rect| {
        let y = shifted(b.y);
        b.h = shifted(b.y + b.h) - y;
        b.y = y;
    };
    for i in &mut scene.items {
        rect(&mut i.bounds);
        if let Some(p) = &mut i.label {
            p.at.y = shifted(p.at.y);
        }
        for part in &mut i.parts {
            match &mut part.outline {
                Outline::Box { rect: b, .. } => rect(b),
                Outline::Path(path) => path.map_points(|p| Point::new(p.x, shifted(p.y))),
            }
        }
        if let Kind::Edge(edge) = &mut i.kind {
            for p in &mut edge.route {
                p.y = shifted(p.y);
            }
            for marker in edge.ends.iter_mut().flatten() {
                marker.at.y = shifted(marker.at.y);
            }
        }
    }
    scene.height = shifted(scene.height);
}

pub(super) fn position(
    scene: &mut Scene,
    forced: bool,
    dynamic: bool,
    body: &str,
) -> Result<(), Diagnostic> {
    let mut headers = Vec::new();
    let mut boundaries = Vec::new();
    for i in &mut scene.items {
        if dynamic && i.role.as_str() == c4::REL_LABEL {
            dynamic_number(i);
        }
        typography(i);
        if matches!(i.role.as_str(), c4::BOUNDARY | c4::DEPLOYMENT) {
            let level = boundaries
                .iter()
                .filter(|b: &&Rect| b.contains(i.bounds.center()))
                .count();
            if !forced && level % 2 == 1 {
                i.style.fill = Some(Paint::SURFACE);
            }
            boundaries.push(i.bounds);
        }
        if matches!(
            i.role.as_str(),
            c4::BOUNDARY_LABEL | c4::BOUNDARY_TYPE | c4::BOUNDARY_DESCR
        ) {
            i.style.halo = Some(if forced {
                Paint::BG
            } else {
                Paint::SURFACE_ALT
            });
            i.style.halo_width = Some(5.);
        }
    }
    if scene.diagram == "class" {
        class_rows(scene, body);
    }
    super::connectors::position(scene);
    // C4 emits boundary headers before relations. Paint them last on a
    // clean halo so even a line crossing a nested group cannot eat its title.
    if scene.diagram == "c4" {
        let mut items = vec![];
        for i in std::mem::take(&mut scene.items) {
            if matches!(
                i.role.as_str(),
                c4::BOUNDARY_LABEL | c4::BOUNDARY_TYPE | c4::BOUNDARY_DESCR
            ) {
                headers.push(i);
            } else {
                items.push(i);
            }
        }
        items.extend(headers);
        scene.items = items;
    }
    for i in &scene.items {
        if let Some(label) = &i.label
            && (!label.at.x.is_finite() || !label.at.y.is_finite())
        {
            return Err(Diagnostic::TooLarge);
        }
    }
    Ok(())
}
