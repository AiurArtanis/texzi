//! Explicit asset-export root and filename rules for a standalone document.

use std::path::{Path, PathBuf};

/// Characters no file name may hold on macOS or Windows, and what stands in for them.
const ILLEGAL: [(char, char); 9] = [('/', '／'), ('\\', '＼'), (':', '：'), ('*', '＊'), ('?', '？'), ('"', '＂'), ('<', '＜'), ('>', '＞'), ('|', '｜')];
/// Longest name kept, in bytes, before the ` (2)` suffix and the extension.
const NAME_BYTES: usize = 120;

/// A title as a file or folder name (no extension): illegal characters become
/// their full-width forms, control characters spaces; no leading `.`, no
/// trailing dot or space (Windows drops them), Windows device names get a
/// `_`, and at most 120 bytes. Empty: `model::untitled()`.
pub fn file_name_for(title: &str) -> String {
    let mut s: String = title.chars().map(|c| match ILLEGAL.iter().find(|(a, _)| *a == c) {
        Some((_, b)) => *b,
        None if c.is_control() => ' ',
        None => c,
    }).collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let mut s = if s.is_empty() { crate::model::untitled().to_string() } else { s.to_string() };
    if s.len() > NAME_BYTES {
        let mut end = NAME_BYTES;
        while !s.is_char_boundary(end) { end -= 1; }
        s.truncate(end);
        s = s.trim_end_matches(['.', ' ']).to_string();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    if reserved { s.insert(stem.len(), '_'); }
    s
}

/// Only export regular files belonging to the caller's chosen root after resolution.
pub(crate) fn export_path_in(root: &Path, src: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let url = crate::markdown::file_url(src);
    let raw = url.as_deref().unwrap_or(Path::new(src));
    let path = root.join(raw).canonicalize().ok()?;
    (path.starts_with(root) && path.is_file()).then_some(path)
}
