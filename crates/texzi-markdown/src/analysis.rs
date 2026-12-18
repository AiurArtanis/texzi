//! Read-only queries for one logical source revision. The document owner
//! shares this handle with its views and replaces it when the revision changes.
//! Each query has its own parser options and publishes only into this snapshot.
use crate::{
    QueryDialect,
    outline::{self, Entry, OutlineError},
    wiki::WikiIndex,
};
use ropey::Rope;
use std::sync::{Arc, OnceLock};

pub type OutlineResult = Result<(Arc<[Entry]>, bool), OutlineError>;

pub struct AnalysisSnapshot {
    revision: u64,
    source: Rope,
    outline: OnceLock<OutlineResult>,
    wiki: OnceLock<Option<WikiIndex>>,
}

impl AnalysisSnapshot {
    pub fn new(revision: u64, source: Rope) -> Self {
        Self {
            revision,
            source,
            outline: OnceLock::new(),
            wiki: OnceLock::new(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn outline_exceeds_budget(&self) -> bool {
        self.source.len_bytes() > outline::MAX_BYTES
    }

    /// A completed outline can be presented on the UI thread without waiting
    /// for another view that may still be building it.
    pub fn ready_outline(&self) -> Option<OutlineResult> {
        self.outline.get().cloned()
    }

    pub fn outline(&self) -> OutlineResult {
        self.outline
            .get_or_init(|| {
                if self.outline_exceeds_budget() {
                    return Err(OutlineError::Limited);
                }
                self.with_source(outline::extract)
                    .map(|(entries, limited)| (Arc::from(entries), limited))
            })
            .clone()
    }

    /// None means parsing failed. A valid index with no links is still Some.
    pub fn wiki(&self) -> Option<&WikiIndex> {
        self.wiki
            .get_or_init(|| {
                self.with_source(|source| {
                    let ast = crate::parse(source, QueryDialect::Wiki).ok()?;
                    Some(WikiIndex::from_ast(source, &ast))
                })
            })
            .as_ref()
    }

    pub fn ready_wiki(&self) -> Option<&WikiIndex> {
        self.wiki.get()?.as_ref()
    }

    fn with_source<T>(&self, query: impl FnOnce(&str) -> T) -> T {
        let slice = self.source.slice(..);
        match slice.as_str() {
            Some(text) => query(text),
            None => query(&slice.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_readers_share_a_result_and_keep_both_dialects() {
        let source = "# $name$ [[Page]]\n\n$[[hidden]]$\n";
        let analysis = AnalysisSnapshot::new(7, Rope::from_str(source));
        assert!(analysis.ready_outline().is_none());
        let entries = std::thread::scope(|threads| {
            let first = threads.spawn(|| analysis.outline().unwrap().0);
            let second = analysis.outline().unwrap().0;
            let first = first.join().unwrap();
            assert!(Arc::ptr_eq(&first, &second));
            first
        });
        assert_eq!(&*entries, outline::extract(source).unwrap().0.as_slice());
        let wiki = analysis.wiki().unwrap();
        assert!(std::ptr::eq(wiki, analysis.wiki().unwrap()));
        assert_eq!(wiki.links(), WikiIndex::new(source).links());
        assert_eq!(wiki.links().len(), 1);
        assert_eq!(analysis.revision(), 7);
    }

    #[test]
    fn exceeding_outline_budget_is_distinct_from_an_empty_index() {
        let source = format!("# First\n{}", "x".repeat(outline::MAX_BYTES));
        let analysis = AnalysisSnapshot::new(0, Rope::from_str(&source));
        assert_eq!(analysis.outline(), Err(OutlineError::Limited));
        assert_eq!(analysis.ready_outline(), Some(Err(OutlineError::Limited)));
        assert!(analysis.wiki.get().is_none());
        let empty = AnalysisSnapshot::new(0, Rope::from_str("plain"));
        assert!(empty.outline().unwrap().0.is_empty());
        assert!(empty.wiki().unwrap().links().is_empty());
    }
}
