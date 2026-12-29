use super::*;
use limu::scene::Step;

struct Wedge {
    center: Point,
    rim: Point,
    radius: f64,
    angle: f64,
}
fn wedge(item: &Item) -> Option<Wedge> {
    let Outline::Path(path) = &item.parts.first()?.outline else {
        return None;
    };
    let mut steps = path.steps();
    let (Step::MoveTo(center), Step::LineTo(start)) = (steps.next()?, steps.next()?) else {
        return None;
    };
    let end = steps
        .filter_map(|s| match s {
            Step::CubeTo(_, _, p) => Some(p),
            _ => None,
        })
        .last()?;
    let a = (start.y - center.y).atan2(start.x - center.x);
    let sweep = ((end.y - center.y).atan2(end.x - center.x) - a).rem_euclid(std::f64::consts::TAU);
    let radius = (start.x - center.x).hypot(start.y - center.y);
    let mid = a + sweep / 2.;
    let rim = Point::new(center.x + mid.cos() * radius, center.y + mid.sin() * radius);
    Some(Wedge {
        center,
        rim,
        radius,
        angle: sweep,
    })
}

// A short ring of strokes inside the wedge, kept away from the text
// baseline. Repeated colors have a different texture even without a legend.
fn texture(w: &Wedge, n: usize, ink: Paint) -> Item {
    let mut path = Path::new();
    let a = (w.rim.y - w.center.y).atan2(w.rim.x - w.center.x);
    let steps = (w.radius * w.angle / 10.).ceil().clamp(1., 96.) as usize;
    let at = |t: f64, r: f64| {
        (
            w.center.x + t.cos() * w.radius * r,
            w.center.y + t.sin() * w.radius * r,
        )
    };
    for i in 0..steps {
        let mid = a + w.angle * ((i as f64 + 0.5) / steps as f64 - 0.5);
        let turn = w.angle / steps as f64 * 0.24;
        let (x, y) = at(mid - turn, 0.84);
        let (u, v) = at(mid + turn, 0.96);
        path.move_to(x, y).line_to(u, v);
        if n >= 16 {
            let (x, y) = at(mid + turn, 0.84);
            let (u, v) = at(mid - turn, 0.96);
            path.move_to(x, y).line_to(u, v);
        }
    }
    mark("pie.hatching", path, ink, 1.5)
}

fn key(role: &'static str, n: usize, at: Point, ink: Paint) -> Item {
    let mut path = glyph(n, at, 4.);
    if n >= 8 {
        path.ellipse(at.x, at.y, 6., 6.);
    }
    if n >= 16 {
        path.ellipse(at.x, at.y, 2., 2.);
    }
    let mut item = mark(role, path, ink, 1.5);
    if n < 5 {
        item.parts[0].paint = Painting::FillAndStroke;
        item.style.fill = Some(ink);
    } else if n >= 8 {
        item.style.dash = dash(n);
    }
    item
}

// Retain literal numeric suffixes when showData is absent. Only pair a
// simple quoted line with its parsed legend ID. Match limu's first value rule.
fn values(body: &str) -> HashMap<&str, &str> {
    let mut values = HashMap::new();
    let mut in_description = false;
    for l in body.split(['\n', '\r']) {
        let l = l.trim();
        if in_description {
            in_description = !l.contains('}');
            continue;
        }
        if l.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("accDescr"))
            && l[8..].trim_start().starts_with('{')
        {
            in_description = !l.contains('}');
            continue;
        }
        if let Some((name, v)) = l.strip_prefix('"').and_then(|s| s.split_once('"'))
            && let Some(value) = v
                .split("%%")
                .next()
                .and_then(|v| v.trim().strip_prefix(':'))
                .map(str::trim)
            && value.bytes().all(|c| c.is_ascii_digit() || c == b'.')
            && value.parse::<f64>().is_ok_and(f64::is_finite)
        {
            values.entry(name).or_insert(value);
        }
    }
    values
}

// limu paints the interior percentages in slice order, then the exterior
// ones in slice order. Pair them by their actual centerlines. Colors repeat
// every eight entries. Zero/tiny shares may have a legend but no wedge.
fn inside(w: &Wedge, point: Point) -> bool {
    let (x, y) = (point.x - w.center.x, point.y - w.center.y);
    let (dx, dy) = (w.rim.x - w.center.x, w.rim.y - w.center.y);
    (x * dy - y * dx).abs() < 1e-5 && x * dx + y * dy > 0.
}

pub(super) fn apply(scene: &mut Scene, th: &Theme, body: &str) -> Result<(), Diagnostic> {
    let mut keys = Vec::new();
    let mut leaders = Vec::new();
    let mut legend = HashMap::new();
    let values = values(body);
    let mut labels = vec![];
    let mut extra = 0.;
    if scene
        .items
        .iter()
        .filter(|i| i.role.as_str() == pie::LEGEND)
        .count()
        > 8
    {
        // Reserve a rail on either side of the circle for the repeated
        // series badges, clear of both percentage labels and the legend.
        extra = 84.;
        scene.width += extra * 2.;
    }
    for (index, item) in scene.items.iter_mut().enumerate() {
        if extra > 0. {
            translate_x(
                item,
                if item.role.as_str() == pie::LEGEND {
                    extra * 2.
                } else {
                    extra
                },
            );
        }
        match item.role.as_str() {
            pie::LEGEND => {
                let n = legend.len();
                let name = item.id.clone().ok_or(Diagnostic::Invalid)?;
                if let Some(value) = values.get(name.as_str())
                    && item.label.as_ref().is_some_and(|p| p.label.text() == name)
                {
                    labels::badge(item, &format!(" [{value}]"));
                }
                if n >= 8 {
                    labels::badge(item, &format!(" S{}", n + 1));
                }
                legend.insert(name, n);
                let bounds = item.label_bounds();
                scene.width = scene.width.max(bounds.x + bounds.w + 16.);
                if let Some(Part {
                    outline: Outline::Box { rect, .. },
                    ..
                }) = item.parts.first()
                {
                    keys.push(key(
                        "pie.legend-key",
                        n,
                        rect.center(),
                        Paint::own(readable(th.bg, th.series[n % 8])),
                    ));
                }
            }
            pie::SLICE_LABEL => labels.push(index),
            _ => {}
        }
    }
    let mut slices = vec![];
    for item in &mut scene.items {
        if item.role.as_str() != pie::SLICE {
            continue;
        }
        item.style.stroke_width = Some(1.8);
        item.style.stroke = Some(Paint::BG);
        let Some(&n) = item.id.as_ref().and_then(|id| legend.get(id)) else {
            continue;
        };
        let ink = Paint::own(readable(th.bg, th.series[n % 8]));
        let w = wedge(item);
        if n >= 8
            && let Some(w) = &w
        {
            leaders.push(texture(w, n, ink));
        }
        if let Some(w) = &w
            && w.angle * w.radius > 32.
        {
            let at = Point::new(
                w.center.x * 0.6 + w.rim.x * 0.4,
                w.center.y * 0.6 + w.rim.y * 0.4,
            );
            keys.push(key("pie.slice-key", n, at, ink));
        }
        slices.push((w, n, ink));
    }
    if slices.len() != labels.len() {
        return Err(Diagnostic::Invalid);
    }
    let mut rails = [Vec::new(), Vec::new()];
    for &idx in &labels {
        let item = &mut scene.items[idx];
        let at = item.label.as_ref().ok_or(Diagnostic::Invalid)?.at;
        let outside = item.style.text == Some(Paint::FG);
        let index = if outside {
            0
        } else {
            slices
                .iter()
                .position(|(w, _, _)| w.as_ref().is_none_or(|w| inside(w, at)))
                .ok_or(Diagnostic::Invalid)?
        };
        let (w, n, ink) = slices.remove(index);
        item.style.text = Some(ink);
        if let Some(w) = w
            && (outside || n >= 8)
        {
            item.style.text = Some(Paint::FG);
            item.style.halo = Some(Paint::BG);
            item.style.halo_width = Some(4.);
            if n >= 8 {
                labels::badge(item, &format!(" S{}", n + 1));
            }
            rails[usize::from(w.rim.x >= w.center.x)].push((idx, w));
        }
    }
    for (side, mut rail) in rails.into_iter().enumerate() {
        let sign = if side == 0 { -1. } else { 1. };
        rail.sort_by(|a, b| a.1.rim.y.total_cmp(&b.1.rim.y));
        let mut next = 0.;
        for (idx, w) in rail {
            let mut path = Path::new();
            let label = scene.items[idx].label.as_mut().ok_or(Diagnostic::Invalid)?;
            path.move_to(w.rim.x, w.rim.y);
            if extra > 0. {
                label.at.x = w.center.x + sign * (w.radius + 50.);
                label.at.y = w.rim.y.max(next);
                next = label.at.y + 23.;
                scene.height = scene.height.max(next);
                path.line_to(w.center.x + sign * (w.radius + 8.), w.rim.y);
            }
            path.line_to(label.at.x, label.at.y);
            leaders.push(mark("pie.leader", path, Paint::LINE, 1.5));
        }
    }
    if let Some(index) = labels.first() {
        scene.items.splice(*index..*index, leaders);
    }
    scene.items.extend(keys);
    Ok(())
}
