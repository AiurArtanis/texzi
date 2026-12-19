//! Format validated document syntax, never a reserialized value. The token
//! spelling (including duplicate JSON keys and arbitrary precision) stays raw.
use super::{BulkPart, Error, Plan, check, contents};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Json(bool),
    JsonLines,
    Toml,
    Xml,
}

impl Format {
    pub(crate) fn extension(ext: &str) -> Option<Self> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "json" => Self::Json(true),
            "jsonl" => Self::JsonLines,
            "toml" => Self::Toml,
            "xml" => Self::Xml,
            _ => return None,
        })
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Json(_) => "JSON",
            Self::JsonLines => "JSONL",
            Self::Toml => "TOML",
            Self::Xml => "XML",
        }
    }
}

impl Plan {
    pub(super) fn format_document(&mut self, format: Format) -> Result<(), Error> {
        let len = self.body.len_bytes();
        if len > 4 * 1024 * 1024 {
            return Err(Error::FormatLimit);
        }
        let raw = contents(&self.body, 0..len).into_owned();
        let mut changes = Vec::new();
        match format {
            Format::Json(pretty) => {
                let input = raw.strip_suffix('\n').unwrap_or(&raw);
                changes.push((0..input.len(), json(input, pretty, 0, format)?));
            }
            Format::JsonLines => {
                let mut offset = 0;
                if raw.is_empty() {
                    return Err(Error::Format("JSONL", 1, 1));
                }
                for (i, line) in raw.split_terminator('\n').enumerate() {
                    check(&self.cancel)?;
                    let out = json(line, false, i, format)?;
                    if out != line {
                        changes.push((offset..offset + line.len(), out))
                    }
                    offset += line.len() + 1;
                }
            }
            Format::Toml => {
                let doc = toml_edit::ImDocument::parse(raw.as_str()).map_err(|e| {
                    let offset = e.span().map_or(0, |r| r.start.min(len));
                    let prefix = &raw[..raw.floor_char_boundary(offset)];
                    Error::Format(
                        "TOML",
                        1 + prefix.matches('\n').count(),
                        1 + prefix.rsplit('\n').next().unwrap_or("").chars().count(),
                    )
                })?;
                assignments(doc.as_table(), &raw, &mut changes);
                changes.sort_unstable_by_key(|(r, _)| r.start);
            }
            Format::Xml => {
                // DTDs (including external entities) stay disabled. Only normalize
                // tag-internal spaces. Whitespace between elements can be text.
                let doc = roxmltree::Document::parse(&raw).map_err(|e| {
                    Error::Format("XML", e.pos().row as usize, e.pos().col as usize)
                })?;
                for node in doc.descendants().filter(|n| n.is_element()) {
                    for attr in node.attributes() {
                        let range = attr.range();
                        let Some(eq) = raw[range.clone()].find('=') else {
                            continue;
                        };
                        let left = range.start + eq;
                        let mut start = left;
                        while start > range.start
                            && matches!(raw.as_bytes()[start - 1], b' ' | b'\t')
                        {
                            start -= 1
                        }
                        let mut end = left + 1;
                        while end < range.end && matches!(raw.as_bytes()[end], b' ' | b'\t') {
                            end += 1
                        }
                        if end - start > 1 {
                            changes.push((start..end, "=".into()))
                        }
                    }
                    let end = node.range().end;
                    if raw[..end].ends_with("/>") {
                        let before = &raw[..end - 2];
                        let start = before.trim_end_matches([' ', '\t']).len();
                        if before.len() - start != 1 || !before.ends_with(' ') {
                            changes.push((start..end - 2, " ".into()));
                        }
                    }
                }
            }
        }
        for (range, replacement) in changes {
            check(&self.cancel)?;
            self.stats.matches += 1;
            self.plan_replacement(range, [BulkPart::Literal(&replacement)])?;
        }
        Ok(())
    }
}

fn assignments(table: &toml_edit::Table, raw: &str, changes: &mut Vec<(Range<usize>, String)>) {
    for (_, item) in table.iter() {
        if let Some(t) = item.as_table() {
            assignments(t, raw, changes)
        } else if let Some(array) = item.as_array_of_tables() {
            for t in array.iter() {
                assignments(t, raw, changes)
            }
        } else if let Some(span) = item.span() {
            let before = raw[..span.start].trim_end_matches([' ', '\t']);
            if let Some(key) = before.strip_suffix('=') {
                let start = key.trim_end_matches([' ', '\t']).len();
                if &raw[start..span.start] != " = " {
                    changes.push((start..span.start, " = ".into()))
                }
            }
        }
    }
}

fn json(input: &str, pretty: bool, row: usize, format: Format) -> Result<String, Error> {
    // Validation only. Never emit the parsed map or a rounded f64.
    serde_json::from_str::<serde_json::Value>(input).map_err(|e| {
        let line = e.line().max(1);
        let text = input.split('\n').nth(line - 1).unwrap_or("");
        let pos = text.floor_char_boundary(e.column().saturating_sub(1).min(text.len()));
        Error::Format(format.name(), row + line, text[..pos].chars().count() + 1)
    })?;
    let mut out = String::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut prev = ' ';
    let newline = |out: &mut String, depth| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', depth * 2));
    };
    for ch in input.chars() {
        if out.len() > 16 * 1024 * 1024 {
            return Err(Error::FormatLimit);
        }
        if quoted {
            out.push(ch);
            if escaped {
                escaped = false
            } else if ch == '\\' {
                escaped = true
            } else if ch == '"' {
                quoted = false
            }
            continue;
        }
        if ch.is_ascii_whitespace() {
            continue;
        }
        if matches!(ch, ']' | '}') {
            depth -= 1;
            if pretty && !matches!(prev, '[' | '{') {
                newline(&mut out, depth)
            }
        } else if pretty && matches!(prev, '[' | '{' | ',') {
            newline(&mut out, depth)
        }
        out.push(ch);
        match ch {
            '[' | '{' => depth += 1,
            ':' if pretty => out.push(' '),
            '"' => quoted = true,
            _ => {}
        }
        prev = ch;
    }
    Ok(out)
}
