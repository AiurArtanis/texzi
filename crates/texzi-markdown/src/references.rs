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

#[cfg(test)]
mod tests {
    use super::DefinitionIndex;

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
