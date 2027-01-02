//! Source-backed Markdown queries over borrowed, logical UTF-8 source.
//! Position zero follows the file BOM. Encoding and line-ending provenance
//! belong to the document Store; none of these queries can mutate it.
pub mod analysis;
pub mod breaks;
pub mod change;
pub mod edit;
pub mod footnote;
pub mod formula;
pub mod html;
pub mod incremental;
mod inline;
pub mod list;
pub mod mapping;
pub mod mermaid;
pub mod outline;
pub mod references;
pub mod rendered;
pub mod spacing;
pub mod spelling;
pub mod splice;
pub mod typing;
pub mod wiki;

use markdown::{ParseOptions, mdast::Node, message::Message};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryDialect {
    Outline,
    Wiki,
}

fn parse(source: &str, dialect: QueryDialect) -> Result<Node, Message> {
    let mut options = ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_flow = true;
    options.constructs.math_text = dialect == QueryDialect::Wiki;
    markdown::to_mdast(source, &options)
}
