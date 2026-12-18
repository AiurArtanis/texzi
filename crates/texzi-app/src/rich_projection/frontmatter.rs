//! Read-only presentation of a file-start YAML property mapping. The Store's
//! source byte range remains authoritative; this module never emits YAML.
use nsh_base::rich_editor::{
    extensions::Extension,
    model::{AttrSpec, Attrs, Fragment, Node, NodeSpec, Schema, TextRender},
};
use serde_json::Value;
use std::{collections::HashSet, ops::Range};

pub(crate) const FRONTMATTER_NODE: &str = "yamlFrontmatter";
const PROPERTY_READ_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrontmatterValue {
    Unset,
    Scalar(String),
    List(Vec<String>),
    Complex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrontmatterField {
    pub key: String,
    pub value: FrontmatterValue,
    pub key_source: Range<usize>,
    pub value_sources: Vec<Range<usize>>,
}

pub(super) struct Header {
    pub span: Range<usize>,
    pub properties: Properties,
}

#[derive(Clone)]
pub(crate) struct Properties {
    pub fields: Vec<FrontmatterField>,
    pub raw_only: bool,
}

pub(super) fn extension() -> Extension {
    Extension::node(FRONTMATTER_NODE, |_| {
        let mut spec = NodeSpec::default();
        spec.group = Some("block".into());
        spec.atom = true;
        spec.isolating = true;
        spec.attrs.push(("raw".into(), AttrSpec::default()));
        spec.render_text = Some(TextRender::new(|node| {
            node.attrs()
                .get("raw")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        }));
        spec
    })
}

pub(super) fn node(schema: &Schema, raw: &str) -> Result<Node, String> {
    let attrs = Attrs::from([("raw".into(), Value::String(raw.into()))]);
    schema
        .node(FRONTMATTER_NODE, Some(attrs), Fragment::empty(), vec![])
        .map_err(super::message)
}

pub(super) fn opening_end(source: &str) -> Option<usize> {
    // Most documents cannot start a header. Avoid scanning a whole long line.
    if !source.starts_with("---") {
        return None;
    }
    let (first, offset) = line_at(source, 0)?;
    is_fence(first).then_some(offset)
}

pub(super) fn read(source: &str) -> Option<Header> {
    let mut offset = opening_end(source)?;
    let mut fields = Vec::<Field<'_>>::new();
    let mut current = None;
    let mut raw_only = false;
    while let Some((line, next)) = line_at(source, offset) {
        if is_fence(line) {
            if let Some(field) = current.take() {
                fields.push(field);
            }
            if fields.is_empty() {
                return None;
            }
            let mut keys = HashSet::new();
            raw_only |= offset > PROPERTY_READ_BYTES
                || fields.iter().any(|field| !keys.insert(field.key.as_str()));
            let fields = if raw_only {
                Vec::new()
            } else {
                fields
                    .into_iter()
                    .map(|field| field.finish(source))
                    .collect()
            };
            return Some(Header {
                span: 0..offset + line.len(),
                properties: Properties { fields, raw_only },
            });
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if next > PROPERTY_READ_BYTES && (current.is_some() || !fields.is_empty()) {
                raw_only = true;
                offset = next;
                continue;
            }
            if line == trimmed
                && let Some((key, key_token, value)) = mapping_line(line)
            {
                if let Some(field) = current.replace(Field {
                    key,
                    key_token,
                    value,
                    following: Vec::new(),
                }) {
                    fields.push(field);
                }
            } else {
                let field = current.as_mut()?;
                // A YAML block sequence can be at the same indentation as its key.
                if line == trimmed && !(field.value.is_empty() && list_item(trimmed).is_some()) {
                    if trimmed == ":" || trimmed.starts_with("? ") || trimmed.starts_with(": ") {
                        raw_only = true;
                        offset = next;
                        continue;
                    }
                    return None;
                }
                field.following.push(trimmed);
            }
        }
        offset = next;
    }
    None
}

fn line_at(source: &str, offset: usize) -> Option<(&str, usize)> {
    let rest = source.get(offset..)?;
    // Each prior call consumes its line ending, including CRLF.
    if rest.is_empty() {
        return None;
    }
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    let eol = match rest.as_bytes().get(end..) {
        Some([b'\r', b'\n', ..]) => 2,
        Some([b'\r' | b'\n', ..]) => 1,
        _ => 0,
    };
    Some((&rest[..end], offset + end + eol))
}

fn is_fence(line: &str) -> bool {
    line.trim_end_matches([' ', '\t']) == "---"
}

struct Field<'a> {
    key: String,
    key_token: &'a str,
    value: &'a str,
    following: Vec<&'a str>,
}

impl Field<'_> {
    fn finish(self, source: &str) -> FrontmatterField {
        let mut value_sources = Vec::new();
        let value = if self.following.is_empty() {
            if matches!(self.value, "" | "~" | "null" | "Null" | "NULL") {
                Some(FrontmatterValue::Unset)
            } else if self.value.starts_with('[') {
                flow_list(self.value).map(|tokens| list_value(source, tokens, &mut value_sources))
            } else {
                scalar(self.value).map(|value| {
                    value_sources.push(token_range(source, self.value));
                    FrontmatterValue::Scalar(value)
                })
            }
        } else if self.value.is_empty() {
            self.following
                .into_iter()
                .map(|line| {
                    let token = list_item(line)?;
                    (!token.is_empty()).then_some(())?;
                    Some((scalar(token)?, token))
                })
                .collect::<Option<Vec<_>>>()
                .map(|tokens| list_value(source, tokens, &mut value_sources))
        } else {
            None
        };
        FrontmatterField {
            key: self.key,
            value: value.unwrap_or(FrontmatterValue::Complex),
            key_source: token_range(source, self.key_token),
            value_sources,
        }
    }
}

fn list_value(
    source: &str,
    tokens: Vec<(String, &str)>,
    ranges: &mut Vec<Range<usize>>,
) -> FrontmatterValue {
    FrontmatterValue::List(
        tokens
            .into_iter()
            .map(|(value, token)| {
                ranges.push(token_range(source, token));
                value
            })
            .collect(),
    )
}

fn token_range(source: &str, token: &str) -> Range<usize> {
    // The parser only gives this function nonempty slices of the same source.
    let start = token.as_ptr() as usize - source.as_ptr() as usize;
    debug_assert_eq!(source.get(start..start + token.len()), Some(token));
    start..start + token.len()
}

fn mapping_line(line: &str) -> Option<(String, &str, &str)> {
    let split = outside_quotes(line, |index, byte| {
        byte == b':'
            && line
                .as_bytes()
                .get(index + 1)
                .is_none_or(u8::is_ascii_whitespace)
    })?;
    let key_token = line[..split].trim();
    let key = scalar(key_token)?;
    if key.is_empty() {
        return None;
    }
    Some((key, key_token, without_comment(&line[split + 1..])))
}

fn list_item(line: &str) -> Option<&str> {
    let value = line.strip_prefix('-')?;
    if !value.is_empty() && !value.starts_with([' ', '\t']) {
        return None;
    }
    Some(without_comment(value))
}

fn without_comment(value: &str) -> &str {
    let end = outside_quotes(value, |index, byte| {
        byte == b'#' && (index == 0 || value.as_bytes()[index - 1].is_ascii_whitespace())
    })
    .unwrap_or(value.len());
    value[..end].trim()
}

fn scalar(value: &str) -> Option<String> {
    if value.starts_with('"') {
        return serde_json::from_str(value).ok();
    }
    if let Some(inner) = value.strip_prefix('\'') {
        let mut inner = inner.strip_suffix('\'')?.chars();
        let mut result = String::new();
        while let Some(ch) = inner.next() {
            if ch == '\'' && inner.next() != Some('\'') {
                return None;
            }
            result.push(ch);
        }
        return Some(result);
    }
    if value.starts_with([
        '[', '{', ']', '}', '&', '*', '!', '|', '>', '?', '@', '`', '%', ',',
    ]) || value.contains(": ")
        || value.contains(":\t")
    {
        return None;
    }
    Some(value.into())
}

fn flow_list(value: &str) -> Option<Vec<(String, &str)>> {
    let mut tail = value.strip_prefix('[')?.strip_suffix(']')?.trim();
    let mut values = Vec::new();
    while !tail.is_empty() {
        let comma = outside_quotes(tail, |_, byte| byte == b',');
        let end = comma.unwrap_or(tail.len());
        let item = tail[..end].trim();
        if item.is_empty() {
            return None;
        }
        values.push((scalar(item)?, item));
        tail = comma.map_or("", |index| tail[index + 1..].trim());
    }
    Some(values)
}

fn outside_quotes(text: &str, mut matches: impl FnMut(usize, u8) -> bool) -> Option<usize> {
    let mut bytes = text.bytes().enumerate().peekable();
    let mut quote = None;
    while let Some((index, byte)) = bytes.next() {
        match quote {
            Some(b'"') if byte == b'\\' => {
                bytes.next();
            }
            Some(b'\'') if byte == b'\'' && bytes.peek().is_some_and(|&(_, next)| next == byte) => {
                bytes.next();
            }
            Some(open) if open == byte => quote = None,
            Some(_) => {}
            None if matches(index, byte) => return Some(index),
            None if matches!(byte, b'\'' | b'"')
                && (index == 0
                    || matches!(text.as_bytes()[index - 1], b' ' | b'\t' | b'[' | b',')) =>
            {
                quote = Some(byte);
            }
            None => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_tokens_keep_exact_source_spans_for_visible_yaml() {
        let source = "---\r\n\"ti\\u0074le\": '海''外' # hidden comment\r\n".to_owned()
            + "tags: [alpha, \"be\\u0074a\"]\r\nlabels:\r\n  - Gamma\r\n"
            + "  - delta # hidden too\r\ncomplex: { x: 1 }\r\n---\r\nBody";
        let header = read(&source).unwrap();
        let fields = header.properties.fields;
        assert_eq!(fields[0].key, "title");
        assert_eq!(fields[0].value, FrontmatterValue::Scalar("海'外".into()));
        assert_eq!(&source[fields[0].key_source.clone()], r#""ti\u0074le""#);
        assert_eq!(&source[fields[0].value_sources[0].clone()], "'海''外'");
        let tokens = |field: &FrontmatterField| {
            field
                .value_sources
                .iter()
                .map(|range| &source[range.clone()])
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fields[1].value,
            FrontmatterValue::List(vec!["alpha".into(), "beta".into()])
        );
        assert_eq!(tokens(&fields[1]), ["alpha", r#""be\u0074a""#]);
        assert_eq!(tokens(&fields[2]), ["Gamma", "delta"]);
        assert!(tokens(&fields[3]).is_empty());
        assert!(source[header.span].ends_with("---"));
    }
}
