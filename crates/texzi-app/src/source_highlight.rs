//! File labels and visual syntax overrides for source editors. Editing rules
//! (pairs, indentation and keys) remain the responsibility of the editor.
use std::path::Path;

use super::large_file::SOURCE_ONLY_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SourceLanguage {
    pub(super) label: &'static str,
    pub(super) badge: &'static str,
    pub(super) highlight_language: &'static str,
}

pub(super) fn identify(path: &Path) -> Option<SourceLanguage> {
    let name = path.file_name()?;
    let extension = if name.eq_ignore_ascii_case(".env") {
        "env"
    } else {
        path.extension()?.to_str()?
    };
    let (label, badge, highlight_language) = match extension.to_ascii_lowercase().as_str() {
        "md" | "markdown" => ("Markdown", "MD", "markdown"),
        "rs" => ("Rust", "RS", "rust"),
        "json" | "jsonc" => ("JSON", "JSON", "json"),
        "toml" => ("TOML", "TOML", "toml"),
        "yaml" | "yml" => ("YAML", "YAML", "yaml"),
        "ini" | "cfg" | "env" => ("INI", "INI", "ini"),
        "js" | "mjs" | "cjs" => ("JavaScript", "JS", "javascript"),
        "jsx" => ("JavaScript", "JS", "jsx"),
        "ts" => ("TypeScript", "TS", "typescript"),
        "tsx" => ("TypeScript", "TS", "tsx"),
        "html" | "htm" => ("HTML", "HTML", "html"),
        "xml" | "svg" => ("HTML", "HTML", "xml"),
        "css" => ("CSS", "CSS", "css"),
        "py" => ("Python", "PY", "python"),
        "sh" | "bash" => ("Shell", "SH", "shell"),
        "ps1" => ("PowerShell", "PS1", "powershell"),
        "c" | "h" => ("C", "C", "c"),
        "cpp" | "hpp" | "cc" => ("C++", "CPP", "cpp"),
        "sql" => ("SQL", "SQL", "sql"),
        "go" => ("Go", "GO", "go"),
        _ => return None,
    };
    Some(SourceLanguage {
        label,
        badge,
        highlight_language,
    })
}

/// Both lengths are already available from the source snapshot. An unsaved
/// edit may cross the budget even when the file originally fit.
pub(super) fn eligible_size(disk_bytes: u64, current_utf8_bytes: usize) -> bool {
    disk_bytes <= SOURCE_ONLY_BYTES && current_utf8_bytes as u64 <= SOURCE_ONLY_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_keep_their_display_group_and_select_the_matching_syntax() {
        for (path, label, badge, syntax) in [
            ("notes.MARKDOWN", "Markdown", "MD", "markdown"),
            ("main.RS", "Rust", "RS", "rust"),
            ("config.JSONC", "JSON", "JSON", "json"),
            ("Cargo.toml", "TOML", "TOML", "toml"),
            ("flow.yml", "YAML", "YAML", "yaml"),
            (".env", "INI", "INI", "ini"),
            ("secrets.ENV", "INI", "INI", "ini"),
            ("bundle.cjs", "JavaScript", "JS", "javascript"),
            ("view.JSX", "JavaScript", "JS", "jsx"),
            ("types.d.ts", "TypeScript", "TS", "typescript"),
            ("view.TSX", "TypeScript", "TS", "tsx"),
            ("drawing.SVG", "HTML", "HTML", "xml"),
            ("index.htm", "HTML", "HTML", "html"),
            ("main.css", "CSS", "CSS", "css"),
            ("main.py", "Python", "PY", "python"),
            ("build.bash", "Shell", "SH", "shell"),
            ("api.h", "C", "C", "c"),
            ("api.HPP", "C++", "CPP", "cpp"),
            ("build.PS1", "PowerShell", "PS1", "powershell"),
            ("query.sql", "SQL", "SQL", "sql"),
            ("main.go", "Go", "GO", "go"),
        ] {
            let kind = identify(Path::new(path)).expect(path);
            assert_eq!(
                (kind.label, kind.badge, kind.highlight_language),
                (label, badge, syntax),
                "{path}"
            );
        }
        for path in [
            "NOTES",
            "Dockerfile",
            ".env.local",
            ".profile",
            "note.log",
            "note.txt",
            "note.js.bak",
            "a.rs/NOTES",
        ] {
            assert_eq!(identify(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn uses_the_inclusive_file_and_live_buffer_budget() {
        let limit = SOURCE_ONLY_BYTES;
        assert!(eligible_size(limit, limit as usize));
        assert!(!eligible_size(limit + 1, 0));
        assert!(!eligible_size(0, limit as usize + 1));
    }
}
