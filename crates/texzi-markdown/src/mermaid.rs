//! Read-only previews of authored Markdown fences. The app schedules the
//! synchronous layout on a bounded worker, and checks both the view token and
//! Request::matches before installing the result. No Store or editor state here.
use limu::scene::{style::Look, svg};
use markdown::mdast::Node;
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

mod budget;
mod offline;
mod presentation;
mod theme;
pub use theme::DiagramTheme;
mod static_svg;
#[cfg(feature = "mermaid-offline")]
pub use offline::OfflineReport;
pub use static_svg::is_static_svg;

pub const MAX_FENCE_BYTES: usize = 16 * 1024;
const MAX_EDGES: usize = 128;
const MAX_SIDE: f64 = 16_384.;
const MAX_SVG_BYTES: usize = 2 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Diagnostic {
    NotMermaid,
    Unclosed,
    Unsupported,
    Invalid,
    Unsafe,
    TooLarge,
    Busy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Flowchart,
    Sequence,
    Mindmap,
    Class,
    State,
    Gantt,
    Pie,
    Journey,
    C4,
}

#[derive(Clone, Debug)]
pub struct Diagram {
    pub kind: Kind,
    pub svg: Arc<[u8]>,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Request {
    fence: Arc<str>,
    start: usize,
    revision: u64,
    theme: DiagramTheme,
    body: Range<usize>,
}

/// For a caller without an existing block map. Parse Markdown, so a literal
/// example inside a longer fence or an HTML block cannot become a new preview.
/// Workbench callers with the exact CodeCard range should use Request::new.
pub fn fence_at(markdown: &str, caret: usize) -> Option<Range<usize>> {
    if !markdown.is_char_boundary(caret) {
        return None;
    }
    let root = crate::parse(markdown, crate::QueryDialect::Wiki).ok()?;
    let mut node = &root;
    loop {
        if let Node::Code(code) = node {
            let p = code.position.as_ref()?;
            let range = p.start.offset..p.end.offset;
            return code
                .lang
                .as_deref()?
                .eq_ignore_ascii_case("mermaid")
                .then_some(range);
        }
        node = node.children()?.iter().find(|child| {
            child
                .position()
                .is_some_and(|p| p.start.offset <= caret && caret <= p.end.offset)
        })?;
    }
}

fn fence_body(fence: &str) -> Result<Range<usize>, Diagnostic> {
    use Diagnostic::*;
    let (header, rest) = fence.split_once('\n').unwrap_or((fence, ""));
    let opener = header.trim_start_matches(' ');
    let mark = opener
        .chars()
        .next()
        .filter(|c| matches!(c, '~' | '\u{60}'))
        .ok_or(NotMermaid)?;
    let info = opener.trim_start_matches(mark);
    let count = opener.len() - info.len();
    if count < 3
        || header.len() - opener.len() > 3
        || (mark == '\u{60}' && info.contains(mark))
        || !info
            .split_ascii_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("mermaid"))
    {
        return Err(NotMermaid);
    }
    let begin = fence.len() - rest.len();
    let mut at = begin;
    for line in rest.split_inclusive('\n') {
        let s = line.trim_end_matches(['\r', '\n']);
        let close = s.trim_start_matches(' ');
        let tail = close.trim_start_matches(mark);
        if s.len() - close.len() <= 3
            && close.len() - tail.len() >= count
            && tail.trim_matches([' ', '\t']).is_empty()
        {
            if at + line.len() != fence.len() {
                return Err(Invalid);
            }
            return Ok(begin..at);
        }
        at += line.len();
    }
    Err(Unclosed)
}

impl Request {
    pub fn new(
        fence: &str,
        start: usize,
        revision: u64,
        theme: impl Into<DiagramTheme>,
    ) -> Result<Self, Diagnostic> {
        if fence.len() > MAX_FENCE_BYTES || start.checked_add(fence.len()).is_none() {
            return Err(Diagnostic::TooLarge);
        }
        let body = fence_body(fence)?;
        Ok(Self {
            fence: fence.into(),
            start,
            revision,
            theme: theme.into(),
            body,
        })
    }

    pub fn source_range(&self) -> Range<usize> {
        self.start..self.start + self.fence.len()
    }

    pub fn body_range(&self) -> Range<usize> {
        self.start + self.body.start..self.start + self.body.end
    }

    pub fn matches(
        &self,
        fence: &str,
        start: usize,
        revision: u64,
        theme: impl Into<DiagramTheme>,
    ) -> bool {
        self.revision == revision
            && self.start == start
            && self.theme == theme.into()
            && &*self.fence == fence
    }

    /// A bounded name for diagnostic text. Never return an arbitrary source line.
    pub fn diagram_name(&self) -> Option<&'static str> {
        let header = budget::preflight(&self.fence[self.body.clone()]).ok()?;
        let word = header.split([' ', '\t', ';', ':']).next()?;
        const HEADERS: &[&str] = &[
            "graph",
            "flowchart",
            "flowchart-elk",
            "sequenceDiagram",
            "mindmap",
            "classDiagram",
            "stateDiagram",
            "stateDiagram-v2",
            "gantt",
            "pie",
            "journey",
            "C4Context",
            "C4Container",
            "C4Component",
            "C4Dynamic",
            "C4Deployment",
            "agentflow-beta",
            "architecture-beta",
            "architecture",
            "block-beta",
            "block",
            "swimlane-beta",
            "erDiagram",
            "usecase-beta",
            "requirementDiagram",
            "requirement",
            "eventmodeling",
            "gitGraph",
            "kanban",
            "timeline",
            "ishikawa-beta",
            "ishikawa",
            "cynefin-beta",
            "wardley-beta",
            "xychart",
            "xychart-beta",
            "quadrantChart",
            "radar-beta",
            "sankey-beta",
            "sankey",
            "treemap",
            "treemap-beta",
            "venn-beta",
            "packet",
            "packet-beta",
            "railroad-beta",
            "railroad-ebnf-beta",
            "railroad-abnf-beta",
            "railroad-peg-beta",
            "treeView-beta",
            "info",
        ];
        HEADERS.iter().copied().find(|&name| word == name)
    }

    pub fn render(&self) -> Result<Diagram, Diagnostic> {
        self.guarded(|header, body| {
            let (scene, svg, _) = self.preview_output(header, body)?;
            let kind = match scene.diagram.as_str() {
                "flowchart" => Kind::Flowchart,
                "sequence" => Kind::Sequence,
                "mindmap" => Kind::Mindmap,
                "class" => Kind::Class,
                "state" => Kind::State,
                "gantt" => Kind::Gantt,
                "pie" => Kind::Pie,
                "journey" => Kind::Journey,
                "c4" => Kind::C4,
                _ => return Err(Diagnostic::Unsupported),
            };
            Ok(Diagram {
                kind,
                svg: svg.into_bytes().into(),
                width: scene.width as f32,
                height: scene.height as f32,
            })
        })
    }

    fn preview_output(
        &self,
        header: &str,
        body: &str,
    ) -> Result<(limu::scene::Scene, String, usize), Diagnostic> {
        let family = offline_family(header);
        if let Some(family) = family {
            offline::input_budget(family, body)?;
        }
        let model = parse(body)?;
        let ty = model.diagram_type();
        if !(matches!(
            ty,
            limu::DiagramType::Flowchart | limu::DiagramType::Sequence | limu::DiagramType::Mindmap
        ) && family.is_none()
            || Some(ty) == family)
        {
            return Err(Diagnostic::Unsupported);
        }
        let mut scene = layout(&model)?;
        let count = if family.is_some() {
            offline::scene_budget(ty, &scene)?
        } else {
            0
        };
        let theme = self.theme.colors();
        presentation::apply(&mut scene, &theme, self.theme.forced(), header, body)?;
        check_size(&scene)?;
        if family.is_some() {
            offline::area_budget(&scene)?;
        }
        let svg = self.static_markup(&scene, theme)?;
        Ok((scene, svg, count))
    }

    fn guarded<T>(
        &self,
        job: impl FnOnce(&str, &str) -> Result<T, Diagnostic> + std::panic::UnwindSafe,
    ) -> Result<T, Diagnostic> {
        let _permit = Permit::acquire()?;
        let body = &self.fence[self.body.clone()];
        std::panic::catch_unwind(|| job(budget::preflight(body)?, body))
            .unwrap_or(Err(Diagnostic::Invalid))
    }

    fn static_markup(
        &self,
        scene: &limu::scene::Scene,
        theme: limu::scene::style::Theme,
    ) -> Result<String, Diagnostic> {
        let markup = svg::render(
            scene,
            &svg::Options {
                // All styles are now typed theme paints or checked opaque colors.
                look: Look::new(theme),
                literal: true,
                image_schemes: Some(vec![]),
                link_schemes: Some(vec![]),
                ..Default::default()
            },
        );
        // Literal colors do not disable the writer's two font CSS variables.
        // Replace only those attributes, never a label containing the same text.
        let markup = markup
            .replace(
                r#"style="font-family:var(--limu-font,sans-serif)""#,
                r#"font-family="Segoe UI Variable Text, Segoe UI, PingFang SC, Microsoft YaHei UI, sans-serif""#,
            )
            .replace(
                r#"font-family="var(--limu-font-mono,monospace)""#,
                r#"font-family="Cascadia Mono, Consolas, Microsoft YaHei UI, monospace""#,
            );
        if markup.len() > MAX_SVG_BYTES {
            return Err(Diagnostic::TooLarge);
        }
        if !is_static_svg(markup.as_bytes()) {
            return Err(Diagnostic::Unsafe);
        }
        Ok(markup)
    }
}

// Same case-sensitive prefixes as the pinned limu detector. A prefix alone
// cannot grant access: the parsed diagram type must agree with the preflight.
fn offline_family(header: &str) -> Option<limu::DiagramType> {
    use limu::DiagramType;
    [
        ("gantt", DiagramType::Gantt),
        ("classDiagram", DiagramType::Class),
        ("stateDiagram", DiagramType::State),
        ("pie", DiagramType::Pie),
        ("journey", DiagramType::Journey),
        ("C4", DiagramType::C4),
    ]
    .into_iter()
    .find_map(|(prefix, family)| header.starts_with(prefix).then_some(family))
}

fn parse(body: &str) -> Result<limu::Diagram, Diagnostic> {
    limu::parse(
        body,
        &limu::ParseOptions {
            limit: Some(MAX_FENCE_BYTES),
            max_edges: Some(MAX_EDGES),
            ..Default::default()
        },
    )
    .map_err(reason)
}

fn layout(model: &limu::Diagram) -> Result<limu::scene::Scene, Diagnostic> {
    let scene = model
        .layout(&limu::layout::Options {
            links: false,
            images: false,
            link_schemes: &[],
            image_schemes: &[],
            padding: Some(16.0),
            monospace: limu::layout::Monospace::MEMBERS,
            ..Default::default()
        })
        .map_err(reason)?;
    if scene.items.is_empty() {
        return Err(Diagnostic::Invalid);
    }
    check_size(&scene)?;
    Ok(scene)
}

fn check_size(scene: &limu::scene::Scene) -> Result<(), Diagnostic> {
    if scene.items.len() > 2048
        || ![scene.width, scene.height]
            .iter()
            .all(|&v| v > 0. && v <= MAX_SIDE)
    {
        return Err(Diagnostic::TooLarge);
    }
    Ok(())
}

fn reason(error: limu::Error) -> Diagnostic {
    match error.code {
        limu::ErrorCode::Limit => Diagnostic::TooLarge,
        limu::ErrorCode::UnsupportedDiagram => Diagnostic::Unsupported,
        _ => Diagnostic::Invalid,
    }
}

static RUNNING: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Permit {
    fn acquire() -> Result<Self, Diagnostic> {
        RUNNING
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 2).then_some(n + 1)
            })
            .map(|_| Self)
            .map_err(|_| Diagnostic::Busy)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
