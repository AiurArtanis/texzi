//! Markdown inside a line, whatever the line starts with.
use markdown::{Constructs, ParseOptions};

/// The editor's rules for what a line holds. Nothing at its start makes a
/// block, so a part of a line can be read on its own.
pub(crate) fn options() -> ParseOptions {
    ParseOptions {
        constructs: Constructs {
            block_quote: false,
            code_fenced: false,
            code_indented: false,
            definition: false,
            heading_atx: false,
            heading_setext: false,
            html_flow: false,
            list_item: false,
            thematic_break: false,
            gfm_strikethrough: true,
            math_text: true,
            ..Constructs::default()
        },
        ..ParseOptions::default()
    }
}
