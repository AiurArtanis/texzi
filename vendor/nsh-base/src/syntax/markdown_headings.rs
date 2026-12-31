//! ATX source colors over the existing Markdown grammar. In particular its
//! list continuation can hide an ATX and its opening rule accepts a missing
//! separator. The real scope at the marker still owns fenced and raw blocks.

use std::{ops::Range, sync::OnceLock};

use syntect::parsing::{Scope, ScopeStack};

use super::{
    Token,
    syntect_syntaxes::{scope_token, scope_token_where},
};

pub(crate) struct HeadingLine {
    pub(crate) marker: Range<usize>,
    can_be_heading: bool,
    /// The block context is not known yet, so the bundled scopes decide.
    guess: bool,
    heading: Option<bool>,
    inherited: Vec<Scope>,
}

impl HeadingLine {
    pub(crate) fn scan(line: &str, document_start: bool, exact_context: bool) -> Option<Self> {
        let bom = if document_start && line.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let indent = line[bom..]
            .bytes()
            .take_while(|b| *b == b' ')
            .take(4)
            .count();
        let start = bom + indent;
        let hashes = line[start..]
            .bytes()
            .take_while(|b| *b == b'#')
            .take(7)
            .count();
        if indent > 3 || hashes == 0 {
            return None;
        }
        let end = start + hashes;
        let separated = line
            .as_bytes()
            .get(end)
            .is_none_or(|b| matches!(b, b' ' | b'\t'));
        let valid = hashes <= 6 && separated;
        Some(Self {
            marker: start..end,
            can_be_heading: valid,
            // Keep the bundled scopes until a parse with block context can
            // tell whether this line interrupts a block or is literal Markdown.
            guess: valid && !exact_context,
            heading: None,
            inherited: Vec::new(),
        })
    }

    pub(crate) fn token(&self) -> Token {
        Token::Heading(self.marker.len() as u8)
    }

    /// The grammar calls the text of a heading a keyword or has only the
    /// first two levels.
    fn level(&self, token: Token) -> Token {
        match token {
            Token::Keyword | Token::Heading(_) => self.token(),
            token => token,
        }
    }

    /// The token by the bundled scopes, if only they can tell so far.
    pub(crate) fn guessed(&mut self, scopes: &ScopeStack, text: &str) -> Option<Option<Token>> {
        if !self.guess {
            return None;
        }
        let heading = self.is_heading(scopes);
        let token = scope_token(scopes, text);
        Some(token.map(|token| if heading { self.level(token) } else { token }))
    }

    pub(crate) fn start_line(&mut self, scopes: &ScopeStack) {
        if self.can_be_heading {
            self.inherited.extend_from_slice(scopes.as_slice());
        }
    }

    /// Call at the first span touching the marker. Subsequent inline scope
    /// changes must not change the containing block's classification.
    pub(crate) fn is_heading(&mut self, scopes: &ScopeStack) -> bool {
        *self.heading.get_or_insert_with(|| {
            self.can_be_heading && !scopes.as_slice().iter().any(|scope| blocks_atx(*scope))
        })
    }

    pub(crate) fn text_token(&self, scopes: &ScopeStack, text: &str) -> Token {
        // A heading starts a new block. Inline spans left open by the
        // preceding paragraph cannot color it, but spans opened here can.
        let inherited = self
            .inherited
            .iter()
            .zip(scopes.as_slice())
            .take_while(|(before, now)| before == now)
            .count();
        scope_token_where(scopes, text, |index, _| index >= inherited)
            .map_or_else(|| self.token(), |token| self.level(token))
    }
}

fn blocks_atx(scope: Scope) -> bool {
    const BLOCKS: &[&str] = &[
        "markup.raw.block",
        "markup.raw.code-fence",
        "meta.code-fence",
        "meta.embedded",
        "meta.tag",
        "meta.disable-markdown",
        "text.html.basic",
        "source",
        "comment",
        "string",
    ];
    static SCOPES: OnceLock<Vec<Scope>> = OnceLock::new();
    SCOPES
        .get_or_init(|| {
            BLOCKS
                .iter()
                .map(|name| Scope::new(name).unwrap())
                .collect()
        })
        .iter()
        .any(|outer| outer.is_prefix_of(scope))
}

/// Ignore only ATX scopes. Setext and inner syntax (emphasis, embedded code,
/// comments) continue to use the existing scope-to-token table.
pub(crate) fn without_atx(scopes: &ScopeStack, text: &str) -> Option<Token> {
    static ATX: OnceLock<[Scope; 4]> = OnceLock::new();
    let atx = ATX.get_or_init(|| {
        [
            "markup.heading.markdown",
            "markup.heading.1.markdown",
            "markup.heading.2.markdown",
            "entity.name.section.markdown",
        ]
        .map(|name| Scope::new(name).unwrap())
    });
    scope_token_where(scopes, text, |_, scope| !atx.contains(&scope))
}
