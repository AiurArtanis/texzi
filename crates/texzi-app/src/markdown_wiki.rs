//! Authored wiki links in an editable Markdown document. All offsets are UTF-8
//! bytes in the source that produced the index. Only activation examines disk.
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(crate) use texzi_markdown::wiki::{WikiIndex, WikiLink};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WikiDestination {
    Current,
    File(PathBuf),
    ExternalPdf(PathBuf),
    ExternalImage(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WikiError {
    UnsavedDocument,
    UnsupportedTarget,
    FileUnavailable,
}

#[path = "markdown_wiki/pdf.rs"]
mod pdf;
pub(crate) use pdf::{markdown_pdf_path, resolve_relative_pdf};

pub(crate) trait WikiTarget {
    fn parts(&self) -> (&str, &str);
    fn heading(&self) -> Option<&str>;
    fn destination(&self, current: Option<&Path>) -> Result<WikiDestination, WikiError>;
}

impl WikiTarget for WikiLink {
    fn parts(&self) -> (&str, &str) {
        texzi_markdown::wiki::target_parts(self.authored_target())
    }

    fn heading(&self) -> Option<&str> {
        let heading = self.parts().1;
        (!heading.is_empty()).then_some(heading)
    }

    /// Resolve only the authored path below the current document's directory.
    /// A similarly named file under a different root is never a substitute.
    fn destination(&self, current: Option<&Path>) -> Result<WikiDestination, WikiError> {
        let name = self.parts().0;
        if name.is_empty() {
            return Ok(WikiDestination::Current);
        }
        if pdf::has_pdf_extension(Path::new(name)) {
            // Wiki targets are authored filenames, not URL-encoded Markdown destinations.
            return resolve_relative_pdf(current, self.authored_target())
                .map(WikiDestination::ExternalPdf);
        }
        let name = name.strip_prefix("./").unwrap_or(name);
        if !name.split('/').all(local_page_name) {
            return Err(WikiError::UnsupportedTarget);
        }
        if let Some(mime) = super::wiki_images::picture_mime(Path::new(name)) {
            if !self.parts().1.is_empty() {
                return Err(WikiError::UnsupportedTarget);
            }
            return pdf::resolve_relative_image(current, name, mime)
                .map(WikiDestination::ExternalImage);
        }
        let current = current.ok_or(WikiError::UnsavedDocument)?;
        let dir = current.parent().ok_or(WikiError::UnsavedDocument)?;
        let mut name = name.to_owned();
        if !is_markdown(Path::new(&name)) {
            name.push_str(".md");
        }
        let candidate = dir.join(name);
        if candidate == current {
            return Ok(WikiDestination::Current);
        }
        let file = fs::canonicalize(candidate).map_err(|_| WikiError::FileUnavailable)?;
        let parent = fs::canonicalize(dir).map_err(|_| WikiError::FileUnavailable)?;
        if !file.starts_with(&parent) || !is_markdown(&file) || !file.is_file() {
            return Err(WikiError::UnsupportedTarget);
        }
        if fs::canonicalize(current).is_ok_and(|source| source == file) {
            Ok(WikiDestination::Current)
        } else {
            Ok(WikiDestination::File(file))
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

pub(crate) fn local_page_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }
    // Windows resolves these to devices, even when the name has an extension.
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

#[cfg(test)]
#[path = "markdown_wiki/tests.rs"]
mod tests;
