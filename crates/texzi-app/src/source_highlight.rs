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

pub(super) const MARKDOWN: SourceLanguage = language("Markdown", "MD", "markdown");

const fn language(
    label: &'static str,
    badge: &'static str,
    highlight_language: &'static str,
) -> SourceLanguage {
    SourceLanguage {
        label,
        badge,
        highlight_language,
    }
}

const LANGUAGES: &[(&[&str], SourceLanguage)] = &[
    (&["md", "markdown"], MARKDOWN),
    (&["rs"], language("Rust", "RS", "rust")),
    (&["java"], language("Java", "JAVA", "java")),
    (
        &["json", "jsonc", "jsonl"],
        language("JSON", "JSON", "json"),
    ),
    (&["toml"], language("TOML", "TOML", "toml")),
    (&["yaml", "yml"], language("YAML", "YAML", "yaml")),
    (&["ini", "cfg", "env"], language("INI", "INI", "ini")),
    (
        &["js", "mjs", "cjs"],
        language("JavaScript", "JS", "javascript"),
    ),
    (&["jsx"], language("JavaScript", "JS", "jsx")),
    (&["ts"], language("TypeScript", "TS", "typescript")),
    (&["tsx"], language("TypeScript", "TS", "tsx")),
    (&["html", "htm"], language("HTML", "HTML", "html")),
    (&["xml", "svg"], language("HTML", "HTML", "xml")),
    (&["css"], language("CSS", "CSS", "css")),
    (&["py"], language("Python", "PY", "python")),
    (&["sh", "bash"], language("Shell", "SH", "shell")),
    (&["ps1"], language("PowerShell", "PS1", "powershell")),
    (&["c", "h"], language("C", "C", "c")),
    (&["cpp", "hpp", "cc"], language("C++", "CPP", "cpp")),
    (&["sql"], language("SQL", "SQL", "sql")),
    (&["go"], language("Go", "GO", "go")),
];

impl SourceLanguage {
    pub(super) fn choice_label(self) -> &'static str {
        match self.highlight_language {
            "jsx" => "JavaScript (JSX)",
            "tsx" => "TypeScript (TSX)",
            "xml" => "XML / SVG",
            _ => self.label,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LanguageMode {
    #[default]
    Automatic,
    PlainText,
    Override(SourceLanguage),
}

impl LanguageMode {
    pub(super) fn effective(self, path: Option<&Path>) -> Option<SourceLanguage> {
        match self {
            Self::Automatic => path.and_then(identify),
            Self::PlainText => None,
            Self::Override(language) => Some(language),
        }
    }

    pub(super) fn choices() -> impl Iterator<Item = Self> {
        [Self::Automatic, Self::PlainText].into_iter().chain(
            LANGUAGES
                .iter()
                .map(|(_, language)| Self::Override(*language)),
        )
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::PlainText => "plaintext",
            Self::Override(language) => language.highlight_language,
        }
    }
}

pub(super) fn identify(path: &Path) -> Option<SourceLanguage> {
    let name = path.file_name()?;
    let extension = if name.eq_ignore_ascii_case(".env") {
        "env"
    } else {
        path.extension()?.to_str()?
    };
    LANGUAGES.iter().find_map(|(extensions, language)| {
        extensions
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(extension))
            .then_some(*language)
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
            ("Main.JAVA", "Java", "JAVA", "java"),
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

    #[test]
    fn manual_modes_are_distinct_from_path_detection_and_can_return_to_automatic() {
        let path = Path::new("view.tsx");
        let known = identify(path).unwrap();
        let choices: Vec<_> = LanguageMode::choices().collect();
        assert_eq!(choices[0], LanguageMode::Automatic);
        assert_eq!(choices[1], LanguageMode::PlainText);
        assert!(choices.contains(&LanguageMode::Override(known)));
        assert_eq!(LanguageMode::Automatic.effective(Some(path)), Some(known));
        assert_eq!(LanguageMode::PlainText.effective(Some(path)), None);
        assert_eq!(
            LanguageMode::Override(MARKDOWN).effective(None),
            Some(MARKDOWN)
        );
        let ids: std::collections::HashSet<_> = choices.iter().map(|mode| mode.id()).collect();
        assert_eq!(ids.len(), choices.len());
    }
}
