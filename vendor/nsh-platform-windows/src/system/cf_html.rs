//! Decode the selected UTF-8 fragment from the registered Windows HTML Format.
//! Offsets refer to bytes from the start of the allocation, including the header.
const MAX_HEADER: usize = 64 * 1024;
const MAX_FRAGMENT: usize = 8 * 1024 * 1024;

pub(super) fn fragment(bytes: &[u8]) -> Option<&str> {
    let mut fields = [None; 4];
    let mut pos = 0;
    let mut version = false;
    loop {
        // The context may be absent (-1). In that case the fragment itself
        // marks the end of the header. Never examine HTML as header fields.
        let first_content = [fields[0], fields[2]]
            .into_iter()
            .flatten()
            .filter_map(|n: i64| usize::try_from(n).ok())
            .min();
        if first_content == Some(pos) {
            break;
        }
        let limit = bytes
            .len()
            .min(MAX_HEADER)
            .min(first_content.unwrap_or(usize::MAX));
        let remaining = bytes.get(pos..limit)?;
        let end = remaining.iter().position(|&b| matches!(b, b'\r' | b'\n'))?;
        let line = &remaining[..end];
        pos += end + 1;
        if remaining[end] == b'\r' && remaining.get(end + 1) == Some(&b'\n') {
            pos += 1;
        }
        if version && line.is_empty() {
            continue;
        }
        let colon = line.iter().position(|&b| b == b':')?;
        let key = &line[..colon];
        let value = &line[colon + 1..];
        if !version {
            if key != b"Version" || !matches!(value.trim_ascii(), b"0.9" | b"1.0") {
                return None;
            }
            version = true;
            continue;
        }
        let index = match key {
            b"StartHTML" => 0,
            b"EndHTML" => 1,
            b"StartFragment" => 2,
            b"EndFragment" => 3,
            _ => continue, // optional selection and source metadata
        };
        let n = std::str::from_utf8(value.trim_ascii())
            .ok()?
            .parse::<i64>()
            .ok()?;
        if fields[index].replace(n).is_some() {
            return None;
        }
    }
    let [
        Some(context_start),
        Some(context_end),
        Some(start),
        Some(end),
    ] = fields
    else {
        return None;
    };
    let start = usize::try_from(start).ok()?;
    let end = usize::try_from(end).ok()?;
    if start < pos || end.checked_sub(start)? > MAX_FRAGMENT {
        return None;
    }
    if (context_start, context_end) != (-1, -1) {
        let lower = usize::try_from(context_start).ok()?;
        let upper = usize::try_from(context_end).ok()?;
        if lower < pos || lower > start || end > upper || upper > bytes.len() {
            return None;
        }
    }
    let raw = bytes.get(start..end)?;
    if raw.contains(&0) {
        return None;
    }
    std::str::from_utf8(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wire(before: &str, body: &str, after: &str, newline: &str, context: bool) -> Vec<u8> {
        let header = |a: i64, b: i64, c: usize, d: usize| {
            format!(
                "Version:1.0{newline}StartHTML:{a:010}{newline}EndHTML:{b:010}{newline}StartFragment:{c:010}{newline}EndFragment:{d:010}{newline}"
            )
        };
        let a = header(0, 0, 0, 0).len();
        let c = a + before.len();
        let d = c + body.len();
        let b = d + after.len();
        let h = if context {
            header(a as i64, b as i64, c, d)
        } else {
            header(-1, -1, c, d)
        };
        [
            h.as_bytes(),
            before.as_bytes(),
            body.as_bytes(),
            after.as_bytes(),
            &[0u8; 6],
        ]
        .concat()
    }
    #[test]
    fn returns_only_original_fragment_including_internal_slice_on_all_header_endings() {
        let html = "<p data-pm-slice=\"1 1 []\"><strong>猫</strong></p>";
        for newline in ["\r\n", "\n", "\r"] {
            let data = wire(
                "<html>邻文<!--StartFragment-->",
                html,
                "<!--EndFragment-->保留</html>",
                newline,
                true,
            );
            assert_eq!(fragment(&data), Some(html));
            assert_eq!(fragment(&wire("", html, "", newline, false)), Some(html));
        }
    }
    #[test]
    fn malformed_headers_and_excessive_fragments_leave_plain_text_available() {
        let data = wire("", "猫", "", "\r\n", true);
        let valid = std::str::from_utf8(&data).unwrap();
        let from = valid.find("猫").unwrap();
        for (name, value) in [
            ("StartFragment", from + 1),
            ("EndHTML", from + 1),
            ("EndFragment", data.len() + 1),
            ("StartHTML", 3),
            ("StartFragment", from + 4),
        ] {
            let field = valid.find(name).unwrap() + name.len() + 1;
            let mut bytes = data.clone();
            bytes[field..field + 10].copy_from_slice(format!("{value:010}").as_bytes());
            assert!(fragment(&bytes).is_none());
        }
        let mut nul = wire("", "abc", "", "\r\n", true);
        let i = nul.windows(3).position(|w| w == b"abc").unwrap();
        nul[i] = 0;
        assert!(fragment(&nul).is_none());
        assert!(
            fragment(&wire(
                "",
                "a".repeat(MAX_FRAGMENT + 1).as_str(),
                "",
                "\n",
                true
            ))
            .is_none()
        );
        assert!(fragment(b"<p>unframed</p>").is_none());
    }
}
