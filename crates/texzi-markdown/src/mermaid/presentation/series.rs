//! Non-color cues for repeated series and for progress states.
use super::*;
use limu::scene::{Path, Point};
use std::collections::HashMap;

mod slices;

pub(super) fn adapt(
    scene: &mut Scene,
    th: &Theme,
    forced: bool,
    body: &str,
) -> Result<(), Diagnostic> {
    match scene.diagram.as_str() {
        "mindmap" => branches(scene, forced),
        "journey" => actors(scene),
        "pie" => slices::apply(scene, th, body)?,
        "gantt" => schedule(scene, forced),
        _ => {}
    }
    Ok(())
}

const DASH: [&[f64]; 8] = [
    &[],
    &[6., 3.],
    &[2., 3.],
    &[8., 3., 2., 3.],
    &[10., 4.],
    &[8., 3., 2., 3., 2., 3.],
    &[4., 2.],
    &[6., 2., 6., 4.],
];
fn dash(index: usize) -> Option<Vec<f64>> {
    let d = match index / 8 {
        0 => DASH[index],
        1 => DASH[1],
        _ => DASH[3],
    };
    (!d.is_empty()).then(|| d.to_vec())
}

fn branches(scene: &mut Scene, forced: bool) {
    // Edges and nodes are both emitted in outline order, with one edge
    // per non-root node. Use the endpoint in the parent box to find depth.
    let mut nodes: Vec<_> = scene
        .items
        .iter()
        .filter(|i| i.role.as_str() == mindmap::NODE)
        .map(|i| i.bounds)
        .collect();
    nodes.reverse();
    let mut parents: Vec<(Rect, usize)> = Vec::new();
    let mut index_tags = Vec::new();
    let mut previous = None;
    for item in &mut scene.items {
        let Some(n) = item
            .tags
            .iter()
            .find_map(|t| t.strip_prefix("section-")?.parse::<usize>().ok())
        else {
            continue;
        };
        let paint = Paint::series(n);
        if item.role.as_str() == mindmap::EDGE {
            let start = item.edge().and_then(|e| e.route.first());
            let depth = start
                .and_then(|p| parents.iter().rev().find(|(r, _)| r.contains(*p)))
                .map_or(1, |(_, level)| level + 1);
            if let Some(rect) = nodes.pop() {
                parents.push((rect, depth));
            }
            item.style.stroke = Some(paint);
            item.style.stroke_width = Some(match depth {
                1 => 2.8,
                2 => 2.,
                _ => 1.5,
            });
            item.style.dash = dash(n);
            if n >= 8 && previous != Some(n) {
                index_tags.push(labels::branch_key(item.bounds.center(), n + 1));
            }
            previous = Some(n);
        } else if item.role.as_str() == mindmap::NODE {
            if !item.parts.is_empty() && !forced {
                item.style.stroke = Some(paint);
                item.style.fill = Some(Paint::SURFACE);
                item.style.fill_opacity = None;
            }
            if item.parts.is_empty() {
                item.style.halo = Some(Paint::BG);
                item.style.halo_width = Some(4.);
            }
        }
    }
    scene.items.extend(index_tags);
}

fn mark(role: &'static str, path: Path, color: Paint, width: f64) -> Item {
    let mut item = Item::new(Kind::Mark, role);
    item.bounds = path.bounds();
    item.parts.push(Part::path(path, Painting::StrokeOnly));
    item.style.stroke = Some(color);
    item.style.stroke_width = Some(width);
    item
}

fn schedule(scene: &mut Scene, forced: bool) {
    let mut today = Vec::new();
    let mut bars = Vec::new();
    let mut labels = Vec::new();
    let mut section = 0;
    let sections: Vec<_> = scene
        .items
        .iter()
        .filter(|i| i.role.as_str() == gantt::SECTION)
        .map(|i| i.bounds)
        .collect();
    for mut item in std::mem::take(&mut scene.items) {
        match item.role.as_str() {
            gantt::TODAY | gantt::VERT => {
                today.push(item);
                continue;
            }
            gantt::TASK => {
                let r = item.bounds;
                if let Some(n) = sections.iter().position(|b| b.contains(r.center())) {
                    section = n;
                }
                let tagged = |tag: &str| item.tags.iter().any(|s| s == tag);
                let (done, active, crit, milestone) = (
                    tagged("done"),
                    tagged("active"),
                    tagged("crit"),
                    tagged("milestone"),
                );
                let ink = if forced {
                    Paint::FG
                } else if crit {
                    Paint::CRITICAL
                } else if done {
                    Paint::BORDER
                } else {
                    Paint::series(section)
                };
                item.style.fill = Some(if milestone {
                    ink
                } else if forced {
                    Paint::BG
                } else {
                    Paint::SURFACE
                });
                item.style.stroke = Some(ink);
                item.style.stroke_width = Some(if active || crit { 2.2 } else { 1.5 });
                if !forced && done {
                    item.style.dash = Some(vec![4., 3.]);
                }
                if let Some(label) = item.label.take() {
                    let mut text = Item::new(Kind::Text, "gantt.task-label");
                    text.bounds = label.bounds();
                    text.label = Some(label);
                    text.style.text = Some(if crit && !forced {
                        Paint::CRITICAL
                    } else {
                        Paint::FG
                    });
                    text.style.halo = Some(Paint::BG);
                    text.style.halo_width = Some(4.);
                    labels.push(text);
                }
                bars.push(item);
                if !milestone && r.w > 5. && r.h > 6. {
                    let mut pattern = Path::new();
                    if done || crit {
                        let h = (r.h - 6.).min(r.w - 5.);
                        let mut x = r.x + 2.5;
                        let step = (r.w / 96.).max(if crit { 7. } else { 11. });
                        while x + h <= r.x + r.w - 2.5 {
                            let (a, b) = if crit { (x, x + h) } else { (x + h, x) };
                            pattern.move_to(a, r.y + r.h - 3.).line_to(b, r.y + 3.);
                            x += step;
                        }
                    }
                    if active {
                        pattern
                            .move_to(r.x + 2., r.y + r.h - 3.)
                            .line_to(r.x + r.w - 2., r.y + r.h - 3.);
                    }
                    if !pattern.is_empty() {
                        bars.push(mark(
                            "gantt.status",
                            pattern,
                            ink,
                            if forced { 1.5 } else { 1. },
                        ));
                    }
                }
                continue;
            }
            _ => {}
        }
        bars.push(item);
    }
    // Reference lines cross the bars, never the task text.
    bars.extend(today);
    bars.extend(labels);
    scene.items = bars;
}

// Map the 8 geometric keys to both the actor dots and their legend copies.
fn glyph(index: usize, at: Point, r: f64) -> Path {
    let mut shape = Path::new();
    let (x, y) = (at.x, at.y);
    match index % 8 {
        0 | 5 => {
            shape.ellipse(x, y, r, r);
        }
        1 | 6 => {
            shape.round_rect(Rect::new(x - r, y - r, r * 2., r * 2.), 0.);
        }
        2 | 4 => {
            let h = if index % 8 == 2 { r } else { -r };
            shape.polygon(&[(x, y - h), (x + r, y + h), (x - r, y + h)]);
        }
        3 => {
            shape.polygon(&[(x, y - r), (x + r, y), (x, y + r), (x - r, y)]);
        }
        _ => {
            shape
                .move_to(x - r, y)
                .line_to(x + r, y)
                .move_to(x, y - r)
                .line_to(x, y + r);
        }
    }
    shape
}
fn translate_x(i: &mut Item, delta: f64) {
    i.bounds.x += delta;
    if let Some(p) = &mut i.label {
        p.at.x += delta;
    }
    for part in &mut i.parts {
        match &mut part.outline {
            Outline::Box { rect, .. } => rect.x += delta,
            Outline::Path(path) => path.map_points(|p| Point::new(p.x + delta, p.y)),
        }
    }
}

fn actors(scene: &mut Scene) {
    let keys: HashMap<_, _> = scene
        .items
        .iter()
        .filter(|i| i.role.as_str() == journey::LEGEND)
        .filter_map(|i| i.id.clone())
        .enumerate()
        .map(|(n, id)| (id, n))
        .collect();
    let mut next = 0.;
    let mut row = None;
    for item in &mut scene.items {
        if !matches!(item.role.as_str(), journey::ACTOR | journey::LEGEND) {
            continue;
        }
        let Some(&index) = item.id.as_ref().and_then(|id| keys.get(id)) else {
            continue;
        };
        let Some(Part {
            outline: Outline::Path(path),
            ..
        }) = item.parts.first()
        else {
            continue;
        };
        let rect = path.bounds();
        let r = rect.w.min(rect.h) * 0.44;
        if r <= 0. {
            continue;
        }
        let mut p = glyph(index, rect.center(), r);
        if index >= 8 {
            p.ellipse(rect.center().x, rect.center().y, r * 0.66, r * 0.66);
        }
        if index >= 16 {
            p.ellipse(rect.center().x, rect.center().y, r / 3., r / 3.);
        }
        item.parts = vec![Part::path(p, Painting::FillAndStroke)];
        item.style.stroke = Some(Paint::series(index));
        item.style.stroke_width = Some(1.5);
        item.style.fill = Some(if index >= 8 || index % 8 >= 5 {
            Paint::BG
        } else {
            Paint::series(index)
        });
        if index >= 8 && item.role.as_str() == journey::LEGEND {
            labels::badge(item, &format!(" S{}", index + 1));
            if row != Some(rect.y) {
                row = Some(rect.y);
                next = 0.;
            }
            let delta = f64::max(0., next - item.bounds.x);
            translate_x(item, delta);
            next = item.bounds.x + item.bounds.w + 12.;
            scene.width = scene.width.max(next + 4.);
        }
    }
}
