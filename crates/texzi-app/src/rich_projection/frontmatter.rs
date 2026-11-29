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

pub(super) fn read(source: &str) -> Option<Header> {
    let (first, mut offset) = line_at(source, 0)?;
    if !is_fence(first) {
        return None;
    }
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
                fields.into_iter().map(Field::finish).collect()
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
                && let Some((key, value)) = mapping_line(line)
            {
                if let Some(field) = current.replace(Field {
                    key,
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
    value: &'a str,
    following: Vec<&'a str>,
}

impl Field<'_> {
    fn finish(self) -> FrontmatterField {
        let value = if self.following.is_empty() {
            if matches!(self.value, "" | "~" | "null" | "Null" | "NULL") {
                Some(FrontmatterValue::Unset)
            } else if self.value.starts_with('[') {
                flow_list(self.value).map(FrontmatterValue::List)
            } else {
                scalar(self.value).map(FrontmatterValue::Scalar)
            }
        } else if self.value.is_empty() {
            self.following
                .into_iter()
                .map(|line| {
                    let item = list_item(line)?;
                    (!item.is_empty()).then_some(())?;
                    scalar(item)
                })
                .collect::<Option<Vec<_>>>()
                .map(FrontmatterValue::List)
        } else {
            None
        };
        FrontmatterField {
            key: self.key,
            value: value.unwrap_or(FrontmatterValue::Complex),
        }
    }
}

fn mapping_line(line: &str) -> Option<(String, &str)> {
    let split = outside_quotes(line, |index, byte| {
        byte == b':'
            && line
                .as_bytes()
                .get(index + 1)
                .is_none_or(u8::is_ascii_whitespace)
    })?;
    let key = scalar(line[..split].trim())?;
    if key.is_empty() {
        return None;
    }
    Some((key, without_comment(&line[split + 1..])))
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

fn flow_list(value: &str) -> Option<Vec<String>> {
    let mut tail = value.strip_prefix('[')?.strip_suffix(']')?.trim();
    let mut values = Vec::new();
    while !tail.is_empty() {
        let comma = outside_quotes(tail, |_, byte| byte == b',');
        let end = comma.unwrap_or(tail.len());
        let item = tail[..end].trim();
        if item.is_empty() {
            return None;
        }
        values.push(scalar(item)?);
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
