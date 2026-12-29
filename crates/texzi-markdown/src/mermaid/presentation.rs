//! Style limu's bounded, typed scene. No source CSS, URLs or markup are copied
//! into the writer. Shape paths and connector endpoints belong to layout.
use super::{
    Diagnostic,
    theme::{contrast, readable},
};
use limu::{
    roles::{c4, class, flowchart, gantt, journey, mindmap, pie, sequence, state},
    scene::{
        Item, Kind, Outline, Painting, Part, Rect, Scene,
        style::{Cap, Color, Join, Paint, Source, Style, Theme},
    },
};

mod connectors;
mod generics;
mod labels;
mod series;
#[cfg(test)]
mod tests;

pub(super) fn apply(
    scene: &mut Scene,
    th: &Theme,
    forced: bool,
    header: &str,
    body: &str,
) -> Result<(), Diagnostic> {
    // Rebuild casings with the *final* stroke widths. An upstream casing can
    // include the opacity or width of a discarded declaration.
    scene
        .items
        .retain(|item| !item.role.as_str().ends_with(".casing"));
    let casing = !forced && scene.items.iter().any(|i| solid(i.author.fill).is_some());
    let mut result = Vec::with_capacity(scene.items.len() + 1);
    let mut grounds = std::collections::HashMap::new();
    for mut item in std::mem::take(&mut scene.items) {
        let author = std::mem::take(&mut item.author);
        item.style.ground = None;
        item.style.text_ground = None;
        item.link = None;
        item.picture = None;
        item.tooltip = None;
        set_role(&mut item);
        if forced {
            force_contrast(&mut item);
        } else {
            apply_author(&mut item, author, th);
        }
        // Class members and cluster titles may be separate scene items, not
        // spans in the item whose fill came from the author.
        let role = item.role.as_str();
        if matches!(
            role,
            class::CLASS | flowchart::CLUSTER | state::COMPOSITE | c4::ELEMENT
        ) && let (Some(id), Some(fill)) = (&item.id, item.style.fill)
        {
            grounds.insert(id.clone(), fill);
        }
        if matches!(
            role,
            class::METHOD
                | class::ATTRIBUTE
                | class::ANNOTATION
                | class::DIVIDER
                | flowchart::CLUSTER_TITLE
                | state::DESCRIPTION
                | c4::ELEMENT_TECHN
                | c4::ELEMENT_DESCR
                | c4::ELEMENT_TYPE
        ) && let Some(ground) = item.id.as_ref().and_then(|id| grounds.get(id)).copied()
        {
            let ink = item.style.text.unwrap_or(Paint::FG).color(th);
            let good = Paint::own(readable(ink, ground.color(th)));
            item.style.text = Some(good);
            if role == class::DIVIDER {
                item.style.stroke = Some(good);
            }
            if role == flowchart::CLUSTER_TITLE {
                item.style.halo = Some(ground);
            }
        }
        if casing && matches!(role, flowchart::EDGE | state::TRANSITION | c4::REL) {
            let mut halo = Item::new(
                Kind::Mark,
                match role {
                    flowchart::EDGE => flowchart::CASING,
                    state::TRANSITION => state::CASING,
                    _ => c4::CASING,
                },
            );
            halo.parts = item.parts.clone();
            for p in &mut halo.parts {
                p.paint = Painting::StrokeOnly;
            }
            halo.bounds = item.bounds;
            halo.style = Style {
                stroke: Some(Paint::BG),
                stroke_width: Some(item.style.stroke_width.unwrap_or(1.6) + 3.4),
                cap: Some(Cap::Round),
                join: Some(Join::Round),
                ..Default::default()
            };
            result.push(halo);
        }
        result.push(item);
    }
    scene.items = result;
    series::adapt(scene, th, forced, body)?;
    labels::position(scene, forced, header.starts_with("C4Dynamic"), body)?;
    let mut paper = Item::new(Kind::Mark, "canvas");
    paper.bounds = Rect::new(0., 0., scene.width, scene.height);
    paper
        .parts
        .push(Part::rect(paper.bounds, false, Painting::FillOnly));
    paper.style.fill = Some(Paint::BG);
    scene.items.insert(0, paper);
    Ok(())
}

fn solid(p: Option<Paint>) -> Option<Color> {
    let p = p?;
    match p.source() {
        Source::Own(c) if c.a == 255 && p.opacity() == 1. && p.base().is_none() => Some(c),
        _ => None,
    }
}

fn apply_author(item: &mut Item, author: Style, th: &Theme) {
    let s = &mut item.style;
    // Only diagram shapes may take an opaque fill. A stroke cannot erase
    // the shape or the edge, even if written as "none" or a huge dash gap.
    if matches!(item.kind, Kind::Node | Kind::Group)
        && let Some(c) = solid(author.fill)
    {
        s.fill = Some(Paint::own(c));
        s.fill_opacity = None;
    }
    if let Some(c) = solid(author.stroke)
        && contrast(c, th.bg) >= 3.0
        && contrast(c, th.surface_alt) >= 3.0
    {
        s.stroke = Some(Paint::own(c));
    }
    if let Some(width) = author.stroke_width.filter(|v| (1.25..=6.).contains(v)) {
        s.stroke_width = Some(width);
    }
    if let Some(dash) = author
        .dash
        .filter(|d| !d.is_empty() && d.len() <= 8 && d.iter().all(|v| (1.0..=16.0).contains(v)))
    {
        s.dash = Some(dash);
    }
    if item.label.is_some() {
        let bg = s
            .fill
            .filter(|p| p.visible())
            .unwrap_or(Paint::BG)
            .color(th);
        if let Some(c) = solid(author.text).filter(|c| contrast(*c, bg) >= 4.5) {
            s.text = Some(Paint::own(c));
        } else if solid(author.fill).is_some() {
            s.text = Some(Paint::own(readable(Color::hex("#181B25"), bg)));
        }
    }
}

fn force_contrast(item: &mut Item) {
    let s = &mut item.style;
    s.opacity = None;
    s.stroke_opacity = None;
    s.fill_opacity = None;
    if s.stroke.is_some_and(|p| p.visible()) {
        s.stroke = Some(Paint::FG);
        s.stroke_width = Some(s.stroke_width.unwrap_or(1.5).max(1.5));
    }
    if matches!(item.kind, Kind::Group | Kind::Node)
        && item.role.as_str() != sequence::NUMBER
        && !matches!(
            item.role.as_str(),
            state::START | state::END | state::FORK | state::JOIN | journey::LEGEND | pie::LEGEND
        )
    {
        if s.fill.is_some_and(|p| p.visible()) {
            s.fill = Some(Paint::BG);
        }
        s.text = Some(Paint::FG);
    }
    if item.role.as_str() == sequence::RECT {
        s.fill = Some(Paint::NONE);
    }
}

fn set_role(item: &mut Item) {
    let role = item.role.as_str();
    let s = &mut item.style;
    let width = match role {
        flowchart::NODE
        | sequence::ACTOR
        | class::CLASS
        | state::STATE
        | journey::TASK
        | c4::ELEMENT => {
            let external = item.tags.iter().any(|t| t == "external");
            s.fill = Some(if external {
                Paint::SURFACE_ALT
            } else {
                Paint::SURFACE
            });
            s.stroke = Some(Paint::BORDER);
            s.text = Some(Paint::FG);
            s.radius = Some(8.);
            if external { 1.4 } else { 1.5 }
        }
        flowchart::CLUSTER
        | class::NAMESPACE
        | sequence::BOX
        | state::COMPOSITE
        | journey::SECTION
        | c4::DEPLOYMENT
        | c4::BOUNDARY => {
            s.fill = Some(Paint::SURFACE_ALT);
            s.stroke = Some(Paint::BORDER);
            s.fill_opacity = None;
            s.text = Some(Paint::FG);
            s.radius = Some(10.);
            if role == c4::BOUNDARY {
                s.dash = Some(vec![5., 4.]);
            }
            1.25
        }
        sequence::NOTE | state::NOTE | class::NOTE => {
            s.fill = Some(Paint::SURFACE_ALT);
            s.stroke = Some(Paint::BORDER);
            s.dash = Some(vec![4., 3.]);
            s.radius = Some(6.);
            1.2
        }
        sequence::ACTIVATION | sequence::FRAME_KIND | mindmap::ROOT | class::INTERFACE => {
            s.stroke = Some(Paint::ACCENT);
            s.fill = Some(Paint::SURFACE);
            s.text = Some(Paint::FG);
            2.
        }
        sequence::DESTROY => {
            s.stroke = Some(Paint::CRITICAL);
            s.fill = Some(Paint::CRITICAL);
            1.8
        }
        sequence::RECT => {
            s.fill = Some(Paint::ACCENT);
            s.fill_opacity = Some(0.1);
            1.
        }
        sequence::NUMBER => {
            s.text = Some(Paint::BG);
            s.fill = Some(Paint::LINE);
            1.
        }
        sequence::FRAME => {
            // limu emits frames above lifelines. An opaque fill here would
            // hide an activation or the inner frame.
            s.stroke = Some(Paint::BORDER);
            s.fill = Some(Paint::NONE);
            1.25
        }
        sequence::LIFELINE | gantt::AXIS | journey::STEM => {
            s.stroke = Some(Paint::LINE);
            1.3
        }
        class::DIVIDER | sequence::DIVIDER | state::DIVIDER => {
            s.stroke = Some(Paint::BORDER);
            1.
        }
        class::NOTE_EDGE | state::NOTE_EDGE => {
            s.stroke = Some(Paint::MUTED);
            s.dash = Some(vec![5., 4.]);
            1.35
        }
        gantt::EXCLUDED => {
            s.fill = Some(Paint::SURFACE_ALT);
            s.dash = Some(vec![4., 4.]);
            s.stroke = Some(Paint::BORDER);
            1.
        }
        gantt::GRID | journey::GRID => {
            s.stroke = Some(Paint::BORDER);
            s.stroke_opacity = Some(0.45);
            0.9
        }
        gantt::TODAY | gantt::VERT => {
            s.stroke = Some(Paint::CRITICAL);
            s.fill = Some(Paint::CRITICAL);
            s.dash = Some(vec![4., 3.]);
            2.
        }
        gantt::TICK
        | journey::SCALE
        | sequence::CONDITION
        | class::ANNOTATION
        | state::DESCRIPTION
        | c4::BOUNDARY_TYPE
        | c4::BOUNDARY_DESCR
        | c4::ELEMENT_TECHN
        | c4::ELEMENT_DESCR
        | c4::ELEMENT_TYPE
        | c4::REL_TECHN => {
            s.text = Some(Paint::MUTED);
            return;
        }
        state::FORK | state::JOIN => {
            if let Some(part) = item.parts.first_mut()
                && let Outline::Box { rect, .. } = &mut part.outline
            {
                if rect.w > rect.h {
                    rect.y += (rect.h - 6.) / 2.;
                    rect.h = 6.;
                } else {
                    rect.x += (rect.w - 6.) / 2.;
                    rect.w = 6.;
                }
            }
            s.fill = Some(Paint::FG);
            s.stroke = Some(Paint::FG);
            1.5
        }
        _ if matches!(item.kind, Kind::Edge(_)) => {
            let thick = s.stroke_width.is_some_and(|w| w >= 2.5);
            s.stroke = Some(Paint::LINE);
            s.cap = Some(Cap::Round);
            s.join = Some(Join::Round);
            if thick { 2.8 } else { 1.6 }
        }
        _ => return,
    };
    s.stroke_width = Some(width);
}
