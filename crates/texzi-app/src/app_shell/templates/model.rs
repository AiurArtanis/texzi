//! Literal templates. Never execute, include, or re-parse the substituted values.
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

const MAX_BYTES: usize = 64 * 1024;
const MAX_FIELDS: usize = 24;

pub(super) fn name_ok(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && s.chars().count() <= 80 && !s.chars().any(char::is_control)
}

pub(super) fn today() -> [u16; 3] {
    let mut time = SYSTEMTIME::default();
    // SAFETY: the clock writes a single SYSTEMTIME to our stack.
    unsafe { GetLocalTime(&mut time) };
    [time.wYear, time.wMonth, time.wDay]
}

pub(super) struct Form {
    literals: Vec<String>,
    pub(super) fields: Vec<String>,
}

impl Form {
    pub(super) fn parse(mut body: &str, title: &str, [y, m, d]: [u16; 3]) -> Option<Self> {
        if body.trim().is_empty()
            || body.len() > MAX_BYTES
            || body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return None;
        }
        let mut literals = Vec::new();
        let mut fields = Vec::new();
        let mut part = String::new();
        let mut expanded = 0usize;
        while let Some((before, rest)) = body.split_once("{{") {
            if before.contains("}}") {
                return None;
            }
            part.push_str(before);
            let (tag, tail) = rest.split_once("}}")?;
            match tag {
                "title" => part.push_str(title),
                "date" => part.push_str(&format!("{y:04}-{m:02}-{d:02}")),
                "date:zh" => part.push_str(&format!("{y}年{m}月{d}日")),
                _ => {
                    let (n, label) = tag.split_once(':')?;
                    if !name_ok(label)
                        || label.contains(['{', '}'])
                        || fields.len() >= MAX_FIELDS
                        || n != (fields.len() + 1).to_string()
                    {
                        return None;
                    }
                    expanded += part.len();
                    literals.push(std::mem::take(&mut part));
                    fields.push(label.into());
                }
            }
            if expanded + part.len() > MAX_BYTES {
                return None;
            }
            body = tail;
        }
        if body.contains("}}") || expanded + part.len() + body.len() > MAX_BYTES {
            return None;
        }
        part.push_str(body);
        literals.push(part);
        Some(Self { literals, fields })
    }

    pub(super) fn render(&self, values: &[String], preview: bool) -> Option<String> {
        if self.fields.len() != values.len() {
            return None;
        }
        let mut text = self.literals[0].clone();
        for (i, value) in values.iter().enumerate() {
            if value.trim().is_empty() && preview {
                text.push_str(&format!("‹{}›", self.fields[i]));
            } else if value.trim().is_empty()
                || value.chars().any(char::is_control)
                || text.len() + value.len() > MAX_BYTES
            {
                return None;
            } else {
                text.push_str(value)
            }
            text.push_str(&self.literals[i + 1]);
        }
        (text.len() <= MAX_BYTES && !text.trim().is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_are_ordered_and_substitution_is_literal() {
        let form = Form::parse(
            "{{title}} {{date:zh}} {{date}}\r\n{{1:对象}} / {{2:事项}}",
            "甲{{date}}",
            [2026, 12, 3],
        )
        .unwrap();
        assert_eq!(
            form.render(&["🙂".into(), "{{title}}".into()], false)
                .unwrap(),
            "甲{{date}} 2026年12月3日 2026-12-03\r\n🙂 / {{title}}"
        );
        assert!(form.render(&[String::new(), "OK".into()], false).is_none());
        assert!(
            form.render(&[String::new(), "OK".into()], true)
                .unwrap()
                .contains("‹对象›")
        );
        for body in [
            "",
            "{{1:}}",
            "{{1:a}}{{1:b}}",
            "{{2:b}}",
            "{{1:a}",
            "}}",
            "{{file:notes.md}}",
            "{{script}}",
            "{{1:x\ny}}",
        ] {
            assert!(Form::parse(body, "title", [2026, 1, 1]).is_none(), "{body}");
        }
    }
}
