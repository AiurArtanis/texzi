use super::*;
use limu::scene::{Path, Point, Step};

fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && a.y < b.y + b.h && b.x < a.x + a.w && b.y < a.y + a.h
}
fn padded(b: Rect, x: f64, y: f64) -> Rect {
    Rect::new(b.x - x, b.y - y, b.w + x * 2., b.h + y * 2.)
}

// A curve stays within the convex hull of its control points. Use a
// conservative box per painted segment, not the whole edge bounding box:
// a long C4 elbow leaves the space between its runs available for labels.
fn footprints(item: &Item) -> Vec<Rect> {
    let mut boxes = vec![];
    let bleed = item.style.stroke_width.unwrap_or(1.6) / 2. + 1.;
    for part in &item.parts {
        let Outline::Path(path) = &part.outline else {
            continue;
        };
        let mut prev = Point::default();
        let mut start = prev;
        for step in path.steps() {
            let (ctrl1, ctrl2, to) = match step {
                Step::MoveTo(p) => {
                    start = p;
                    prev = p;
                    continue;
                }
                Step::LineTo(p) => (prev, p, p),
                Step::QuadTo(a, p) => (a, a, p),
                Step::CubeTo(a, b, p) => (a, b, p),
                Step::Close => (start, start, start),
            };
            let x = prev.x.min(ctrl1.x).min(ctrl2.x).min(to.x);
            let y = prev.y.min(ctrl1.y).min(ctrl2.y).min(to.y);
            let w = prev.x.max(ctrl1.x).max(ctrl2.x).max(to.x) - x;
            let h = prev.y.max(ctrl1.y).max(ctrl2.y).max(to.y) - y;
            boxes.push(padded(Rect::new(x, y, w, h), bleed, bleed));
            prev = to;
        }
    }
    boxes
}

pub(super) fn position(scene: &mut Scene) {
    let mut foreign = Vec::new();
    let mut guides = Vec::new();
    let mut taken = Vec::new();
    for item in &scene.items {
        if let Some(edge) = item.edge() {
            if matches!(
                item.role.as_str(),
                c4::REL | flowchart::EDGE | class::RELATION | sequence::MESSAGE | state::TRANSITION
            ) {
                foreign.push((item.id.clone(), footprints(item)));
            }
            for m in edge.ends.iter().flatten() {
                let reach = if item.role.as_str() == class::RELATION {
                    16.
                } else {
                    8.
                };
                let (dx, dy) = (m.dx * reach, m.dy * reach);
                taken.push(padded(
                    Rect::new(m.at.x - dx.max(0.), m.at.y - dy.max(0.), dx.abs(), dy.abs()),
                    8. + 6. * m.dy.abs(),
                    8. + 6. * m.dx.abs(),
                ));
            }
        } else if matches!(item.kind, Kind::Node) {
            taken.push(item.bounds);
        } else if item.role.as_str().ends_with(".title")
            || matches!(
                item.role.as_str(),
                c4::BOUNDARY_LABEL
                    | c4::BOUNDARY_TYPE
                    | c4::BOUNDARY_DESCR
                    | class::NAMESPACE_TITLE
                    | flowchart::CLUSTER_TITLE
            )
            || matches!(item.kind, Kind::Group) && item.label.is_some()
        {
            taken.push(item.label_bounds());
        }
    }
    for index in 0..scene.items.len() {
        let item = &scene.items[index];
        let r = item.role.as_str();
        if !matches!(
            r,
            flowchart::EDGE_LABEL
                | "mindmap.branch-key"
                | class::EDGE_LABEL
                | class::CARDINALITY
                | state::EDGE_LABEL
                | sequence::MESSAGE_LABEL
                | c4::REL_LABEL
                | gantt::VERT_LABEL
        ) {
            continue;
        }
        let adjacent = if r == c4::REL_LABEL {
            scene
                .items
                .get(index + 1)
                .filter(|n| n.role.as_str() == c4::REL_TECHN && n.id == item.id)
        } else {
            None
        };
        let mut b = padded(item.label_bounds(), 5., 2.);
        if let Some(second) = adjacent {
            let next = padded(second.label_bounds(), 5., 2.);
            let right = (b.x + b.w).max(next.x + next.w);
            b.x = b.x.min(next.x);
            b.w = right - b.x;
            b.h = next.y + next.h - b.y;
        }
        let clear = |a: Rect| {
            a.x >= 1.
                && a.y >= 1.
                && a.x + a.w < scene.width
                && a.y + a.h < scene.height
                && !taken.iter().any(|&other| intersects(a, other))
                && !foreign.iter().any(|(id, segments)| {
                    (id.is_none() || id != &item.id) && segments.iter().any(|b| intersects(a, *b))
                })
        };
        let mut pos = clear(b).then_some(b);
        if pos.is_none() {
            'search: for distance in [4., 8., 12., 16., 24., 32., 40., 48., 64.] {
                for (x, y) in [
                    (1., 0.),
                    (-1., 0.),
                    (0., 1.),
                    (0., -1.),
                    (1., 1.),
                    (-1., 1.),
                    (1., -1.),
                    (-1., -1.),
                ] {
                    let candidate = b.moved(x * distance, y * distance);
                    if clear(candidate) {
                        pos = Some(candidate);
                        break 'search;
                    }
                }
            }
        }
        // Never paint an opaque fallback over a conflicting arrow or
        // title. Keep the measured pair together on a new callout row.
        // The normal scene count, side and area guards run again after this.
        let pos = pos.unwrap_or_else(|| {
            scene.width = scene.width.max(b.w + 32.);
            let p = Rect::new(
                b.x.clamp(8., scene.width - b.w - 8.),
                scene.height + 8.,
                b.w,
                b.h,
            );
            scene.height = p.y + p.h + 12.;
            let mut line = Path::new();
            line.move_to(b.center().x, b.center().y)
                .line_to(p.center().x, p.y);
            let mut guide = Item::new(Kind::Mark, "label.leader");
            guide.bounds = line.bounds();
            guide.parts.push(Part::path(line, Painting::StrokeOnly));
            guide.style.stroke_width = Some(1.5);
            guide.style.stroke = Some(Paint::MUTED);
            guide.style.dash = Some(vec![2., 3.]);
            guides.push(guide);
            p
        });
        let twin = adjacent.is_some();
        taken.push(pos);
        for i in &mut scene.items[index..=index + usize::from(twin)] {
            if let Some(label) = &mut i.label {
                label.at.x += pos.x - b.x;
                label.at.y += pos.y - b.y;
            }
        }
        let i = &mut scene.items[index];
        i.bounds = pos;
        i.parts = vec![Part::rect(pos, true, Painting::FillOnly)];
        i.style.fill = Some(Paint::BG);
        i.style.radius = Some(4.);
        i.style.fill_opacity = None;
        i.style.text.get_or_insert(Paint::FG);
    }
    // Route secondary guides underneath every original mark.
    scene.items.splice(..0, guides);
}
