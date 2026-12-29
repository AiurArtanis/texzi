//! Optional, non-interactive checks. No preview payload or scene escapes this
//! path. The workbench does not select these parsers, even in an all-feature build.
use super::{Diagnostic, Request, budget::MAX_STATEMENTS, layout, offline_family, parse};
use limu::{DiagramType, roles, scene::Scene};

// Separate caps for work that is not proportional to the number of lines.
const MAX_DEPTH: usize = 16;
const MAX_DURATION_DAYS: f64 = 10_000.;
const MAX_NATURAL_AREA: f64 = 12_000_000.;

/// Resource observations after a successful parse, layout and static SVG check.
/// Dimensions are natural layout units, not the size of an allocated bitmap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OfflineReport {
    pub kind: &'static str,
    pub width: f64,
    pub height: f64,
    pub scene_items: usize,
    /// Structural roles only, excluding e.g. dividers and label backgrounds.
    pub structural_items: usize,
    pub svg_bytes: usize,
}

impl Request {
    /// Inspect the six additional families without publishing a preview.
    /// Shares the renderer's two permits and all source and output limits.
    pub fn inspect_offline(&self) -> Result<OfflineReport, Diagnostic> {
        self.guarded(|header, body| {
            let (report, _, _) = self.offline_output(header, body)?;
            Ok(report)
        })
    }

    // Produce the validated artifacts once. Until a preview consumer exists,
    // only their measurements are returned to the caller.
    fn offline_output(
        &self,
        header: &str,
        body: &str,
    ) -> Result<(OfflineReport, Scene, String), Diagnostic> {
        let family = offline_family(header).ok_or(Diagnostic::Unsupported)?;
        input_budget(family, body)?;
        let model = parse(body)?;
        if model.diagram_type() != family {
            return Err(Diagnostic::Unsupported);
        }
        let scene = layout(&model)?;
        let structural_items = scene_budget(family, &scene)?;
        let svg = self.static_markup(&scene)?;
        let report = OfflineReport {
            kind: family.name(),
            width: scene.width,
            height: scene.height,
            scene_items: scene.items.len(),
            structural_items,
            svg_bytes: svg.len(),
        };
        Ok((report, scene, svg))
    }
}

// limu's max_edges applies to flowcharts, not to these languages. Bound
// expansions that are cheap to request on a single line before layout.
fn input_budget(family: DiagramType, body: &str) -> Result<(), Diagnostic> {
    let mut depth: usize = 0;
    let mut actors = 0;
    let mut days = 0.;
    for line in body.split(['\r', '\n']).map(str::trim_start) {
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        match family {
            DiagramType::Journey => {
                // Each name (including a repeated one) adds an actor mark.
                if let Some(names) = line.split(':').nth(2) {
                    actors += names.split(',').count();
                    if actors > MAX_STATEMENTS {
                        return Err(Diagnostic::TooLarge);
                    }
                }
            }
            DiagramType::Gantt => {
                // Calendar exclusions can require stepping through each day.
                // Dates and dependency expressions are resolved by limu.
                if let Some((_, fields)) = line.split_once(':') {
                    days += duration_days(fields.rsplit(',').next().unwrap_or("").trim());
                    if days > MAX_DURATION_DAYS {
                        return Err(Diagnostic::TooLarge);
                    }
                }
            }
            DiagramType::Class | DiagramType::State | DiagramType::C4 => {
                let mut quoted = false;
                for c in line.chars() {
                    match c {
                        '"' => quoted = !quoted,
                        '{' if !quoted => {
                            depth += 1;
                            if depth > MAX_DEPTH {
                                return Err(Diagnostic::TooLarge);
                            }
                        }
                        '}' if !quoted => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn duration_days(field: &str) -> f64 {
    let end = field.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let factor = match &field[end.len()..] {
        "y" => 366.,
        "M" => 31.,
        "w" => 7.,
        "d" => 1.,
        "h" => 1. / 24.,
        "m" => 1. / 1440.,
        "s" => 1. / 86_400.,
        "ms" => 1. / 86_400_000.,
        _ => return 0.,
    };
    end.parse::<f64>().unwrap_or(0.).max(0.) * factor
}

// Count structural roles rather than decorations (one class, for example,
// can produce separate labels, dividers, a box and member rows).
fn scene_budget(family: DiagramType, scene: &Scene) -> Result<usize, Diagnostic> {
    use roles::{c4, class, gantt, journey, pie, state};
    let structural: &[&str] = match family {
        DiagramType::Gantt => &[gantt::TASK, gantt::VERT, gantt::SECTION],
        DiagramType::Class => &[
            class::CLASS,
            class::METHOD,
            class::ATTRIBUTE,
            class::RELATION,
        ],
        DiagramType::State => &[state::STATE, state::TRANSITION, state::COMPOSITE],
        DiagramType::Pie => &[pie::SLICE],
        DiagramType::Journey => &[journey::TASK, journey::SECTION, journey::ACTOR],
        DiagramType::C4 => &[c4::ELEMENT, c4::BOUNDARY, c4::REL, c4::DEPLOYMENT],
        _ => return Err(Diagnostic::Unsupported),
    };
    let count = scene
        .items
        .iter()
        .filter(|item| {
            structural.contains(&item.role.as_str())
            // The outer border uses the same role as a slice but has no id.
            && (item.role.as_str() != pie::SLICE || item.id.is_some())
        })
        .count();
    if scene.width.ceil() * scene.height.ceil() > MAX_NATURAL_AREA || count > MAX_STATEMENTS {
        return Err(Diagnostic::TooLarge);
    }
    if count == 0 {
        return Err(Diagnostic::Invalid);
    }
    Ok(count)
}

#[cfg(test)]
mod tests;
