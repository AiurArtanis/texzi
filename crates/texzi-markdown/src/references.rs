//! Reference definitions collected in the parser's document order. The caller
//! supplies identifiers under its own dialect and retains ownership of values.
use std::collections::HashMap;

pub struct DefinitionIndex<V> {
    first: HashMap<String, V>,
}

impl<V> Default for DefinitionIndex<V> {
    fn default() -> Self {
        Self {
            first: HashMap::new(),
        }
    }
}

impl<'a, V> FromIterator<(&'a str, V)> for DefinitionIndex<V> {
    fn from_iter<T: IntoIterator<Item = (&'a str, V)>>(entries: T) -> Self {
        let mut index = Self::default();
        for (id, value) in entries {
            index.first.entry(id.to_lowercase()).or_insert(value);
        }
        index
    }
}

impl<V> DefinitionIndex<V> {
    /// Same Unicode lowercase comparison as the projection importer. Additional
    /// whitespace normalization belongs to the parser that produced the id.
    pub fn get(&self, id: &str) -> Option<&V> {
        if id.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
            self.first.get(id)
        } else {
            self.first.get(&id.to_lowercase())
        }
    }
}

/// Unlike link definitions, a footnote label must match the author's exact
/// spelling. Values are positions in a single projected document.
#[derive(Default)]
pub struct FootnoteIndex(HashMap<Box<str>, usize>);

impl FootnoteIndex {
    pub fn from_paragraphs<'a>(definitions: impl Iterator<Item = (&'a str, usize)>) -> Self {
        let mut result = Self::default();
        for (label, at) in definitions {
            result.0.entry(label.into()).or_insert(at);
        }
        result
    }

    pub fn destination(&self, label: &str) -> Option<usize> {
        self.0.get(label).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::{DefinitionIndex, FootnoteIndex};

    #[test]
    fn footnotes_keep_the_first_exact_label_including_case() {
        let index = FootnoteIndex::from_paragraphs([("A", 8), ("a", 16), ("A", 24)].into_iter());
        assert_eq!(index.destination("A"), Some(8));
        assert_eq!(index.destination("a"), Some(16));
        assert_eq!(index.destination(" a"), None);
    }

    #[test]
    fn first_definition_and_unicode_lowercase_match_the_previous_ordered_lookup() {
        let entries = [
            ("AbC", 1),
            ("abc", 2),
            ("İ", 3),
            ("i\u{307}", 4),
            ("SS", 5),
            ("ß", 6),
            ("two  spaces", 7),
        ];
        let index = DefinitionIndex::from_iter(entries);
        for id in [
            "ABC",
            "abc",
            "İ",
            "i\u{307}",
            "i",
            "ss",
            "ß",
            "two  spaces",
            "two spaces",
            "missing",
        ] {
            assert_eq!(
                index.get(id),
                entries
                    .iter()
                    .find(|(key, _)| key.to_lowercase() == id.to_lowercase())
                    .map(|(_, value)| value),
                "{id:?}"
            );
        }
    }
}
