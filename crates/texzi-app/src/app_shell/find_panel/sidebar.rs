//! File mode of the sidebar shares the editor's search engine, but owns its
//! query and scope separately from the floating Ctrl+F panel.
use super::*;
pub(super) mod card;

type SavedScope = (std::rc::Weak<Document>, Rc<RefCell<SearchScope>>);
pub(super) struct LocalSession {
    pub query: String,
    pub flags: SearchFlags,
    pub scoped: bool,
    pub last_scope: Option<SavedScope>,
}

pub(super) fn showing(s: &Shell) -> bool {
    s.panel.get() == "folder" && !sidebar_search::folder_scope(s)
}

pub(super) fn card_visibility(
    s: &Shell,
    doc: &Document,
) -> Option<frontmatter_card::SearchVisibility> {
    if showing(s) && doc.displayed_rich() && !s.find_panel.regex.get() {
        frontmatter_card::search_visibility(doc)
    } else {
        None
    }
}

/// The property atom has no interior text caret. Freeze its source spans and
/// the ordinary editor's rich positions separately for the same query.
pub(super) fn scan_ranges(
    s: &Shell,
    doc: &Document,
    revision: texzi_document::Revision,
) -> Result<(Option<Vec<Range<usize>>>, Option<card::Request>), String> {
    let st = &s.find_panel;
    let selected = if st.scoped.get() {
        let scope = st.scope.borrow();
        Some(
            scope
                .as_ref()
                .ok_or(crate::i18n::text(
                    "findSidebar.selectTextInThisEditorGroupFirst",
                ))?
                .borrow()
                .ranges(revision)?,
        )
    } else {
        None
    };
    let Some(visibility) = st.card_visibility.get() else {
        let selected = if doc.displayed_rich() {
            selected
                .map(|ranges| doc.gate.find_rich_scope(&ranges))
                .transpose()?
        } else {
            selected
        };
        return Ok((selected, None));
    };
    let cached = st
        .subject
        .borrow()
        .as_ref()
        .and_then(Subject::card)
        .map(|c| c.header.clone());
    let (header, content) = if let Some(span) = cached {
        (span, None)
    } else {
        let data = frontmatter_card::search_content(doc, visibility).ok_or(crate::i18n::text(
            "findSidebar.notePropertiesAreNotReadyYet",
        ))?;
        (data.source.clone(), Some(data))
    };
    let body = selected
        .as_ref()
        .map(|ranges| {
            doc.gate
                .with_visible_projection(revision.0, |p| {
                    let mut body = Vec::new();
                    for r in ranges {
                        if r.end <= header.end {
                            continue;
                        }
                        let start = if r.start <= header.end {
                            1
                        } else {
                            p.rich_position(r.start).ok_or(crate::i18n::text(
                                "findSidebar.cannotMapTheStartOfTheEditor",
                            ))?
                        };
                        let end = p
                            .rich_position(r.end)
                            .ok_or(crate::i18n::text("findSidebar.cannotMapTheEndOfTheEditor"))?;
                        if start < end {
                            body.push(start..end);
                        }
                    }
                    Ok::<_, String>(body)
                })
                .ok_or(crate::i18n::text("findSidebar.theEditorIsNotReadyYet"))?
        })
        .transpose()?;
    Ok((
        body,
        Some(card::Request {
            content,
            selected_source: selected,
        }),
    ))
}

pub(super) fn attach(s: &Rc<Shell>, doc: &Rc<Document>) {
    let st = &s.find_panel;
    // A selection in another pane must never silently become a whole-document search.
    let needs_scope = st.sidebar_wants_scope.get();
    st.close();
    let flags = s.search_flags.get();
    st.sidebar_session.replace(Some(LocalSession {
        query: st.query.get(),
        scoped: st.scoped.get(),
        flags: SearchFlags {
            options: Options {
                case_sensitive: st.case.get(),
                whole_word: st.word.get(),
            },
            regex: st.regex.get(),
        },
        last_scope: st.last_scope.take(),
    }));
    st.target.replace(Some(doc.clone()));
    st.scoped.set(needs_scope);
    st.query.set(s.search_query.get());
    st.case.set(flags.options.case_sensitive);
    st.word.set(flags.options.whole_word);
    st.regex.set(flags.regex);
    if let Err(error) = st.observe_selection(doc) {
        st.status.set(error);
        return;
    }
    if needs_scope {
        st.scope.replace(st.capture.latest());
    }
    set_version(s, doc);
    if flags.regex && !source_mode(s, doc) {
        return;
    }
    refresh(s, Intent::Count, true);
}

/// Manual selection changes in this pane redefine an active sidebar scope. An
/// edit maps the already frozen anchors through the Store, and navigating a hit
/// leaves ScopeCapture's last manual selection in place.
pub(super) fn observe_scope(s: &Rc<Shell>, doc: &Rc<Document>, version: (u64, bool)) {
    let st = &s.find_panel;
    let before = st.capture.latest();
    if let Err(error) = st.observe_selection(doc) {
        st.status.set(error);
        return;
    }
    if !st.scoped.get() || st.version.get() != Some(version) {
        return;
    }
    let after = st.capture.latest();
    let changed = match (&before, &after) {
        (Some(old), Some(new)) => !Rc::ptr_eq(old, new),
        (None, None) => false,
        _ => true,
    };
    if changed {
        st.scope.replace(after);
        refresh(s, Intent::Count, false);
    }
}

pub(in crate::app_shell) fn sidebar_query_changed(s: &Rc<Shell>, value: &str) {
    if showing(s) {
        query_changed(s, value);
    }
}

pub(in crate::app_shell) fn sidebar_composition(s: &Rc<Shell>, composing: bool) {
    s.search_composing.set(composing);
    if !showing(s) {
        return;
    }
    let st = &s.find_panel;
    let was = st.composing_query.get();
    st.composing_query.set(composing);
    if composing {
        st.supersede();
        st.set_index(None);
        st.clear_marks();
        s.sidebar_selected.set(None);
        if let Some(doc) = st.target.borrow().as_ref() {
            frontmatter_card::clear_search_hit(doc);
        }
    } else if was {
        refresh(s, Intent::Count, true);
    }
}

pub(in crate::app_shell) fn sidebar_submit(s: &Rc<Shell>) {
    if showing(s) && !s.find_panel.editing() {
        super::navigate(s, false);
    }
}
pub(in crate::app_shell) fn sidebar_toggle(s: &Rc<Shell>, which: Toggle) {
    if s.search_composing.get() {
        return;
    }
    if showing(s) {
        change(s, which);
        let st = &s.find_panel;
        if which == Toggle::Selection {
            st.sidebar_wants_scope.set(st.scoped.get());
        }
        s.search_flags.set(SearchFlags {
            options: Options {
                case_sensitive: st.case.get(),
                whole_word: st.word.get(),
            },
            regex: st.regex.get(),
        });
    } else {
        s.search_flags.update(|flags| match which {
            Toggle::Case => flags.options.case_sensitive = !flags.options.case_sensitive,
            Toggle::Word => flags.options.whole_word = !flags.options.whole_word,
            Toggle::Regex => flags.regex = !flags.regex,
            Toggle::Selection => {}
        });
    }
}

pub(in crate::app_shell) fn sidebar_scope(s: &Shell) -> (bool, bool, String) {
    let st = &s.find_panel;
    let Some(doc) = s.current() else {
        return (
            false,
            false,
            crate::i18n::text("search.noActiveFile").into(),
        );
    };
    if !doc.editable_body_ready() {
        return (
            false,
            false,
            crate::i18n::text("findSidebar.fullFileSearchIsUnavailablePagePreview").into(),
        );
    }
    (
        st.scoped.get(),
        st.has_scope.get(),
        if !st.has_scope.get() && !st.scoped.get() {
            crate::i18n::format(
                "find.limitHint",
                &[("name", &doc.name()), ("scope", &st.scope_summary(&doc))],
            )
        } else {
            format!("{} · {}", doc.name(), st.scope_summary(&doc))
        },
    )
}

pub(in crate::app_shell) fn sidebar_scope_lines(s: &Shell) -> Option<usize> {
    let st = &s.find_panel;
    if !st.scoped.get() || !showing(s) {
        return None;
    }
    let doc = target(s)?;
    // Refresh invalidates the marks when the frozen ranges or revision change.
    st.marks_rev.get();
    let (snapshot, _) = doc.source.search_snapshot().ok()?;
    let mut lines = st
        .scope
        .borrow()
        .as_ref()?
        .borrow()
        .ranges(snapshot.revision)
        .ok()?
        .into_iter()
        .map(|range| {
            let (first, _) = snapshot.body.line_column(range.start).ok()?;
            let (last, column) = snapshot.body.line_column(range.end).ok()?;
            Some((first, last - usize::from(column == 1)))
        })
        .collect::<Option<Vec<_>>>()?;
    lines.sort_unstable();
    let (mut count, mut covered) = (0, 0);
    for (first, last) in lines {
        let first = first.max(covered + 1);
        if first <= last {
            count += last - first + 1;
            covered = last;
        }
    }
    (count != 0).then_some(count)
}

pub(in crate::app_shell) fn sidebar_pending(s: &Shell) -> (bool, String) {
    (s.find_panel.busy.get(), s.find_panel.status.get())
}

pub(in crate::app_shell) fn sidebar_cancel(s: &Shell) {
    let st = &s.find_panel;
    if let Some(doc) = st.target.borrow().as_ref() {
        frontmatter_card::clear_search_hit(doc);
    }
    st.supersede();
    st.retire_query();
    st.set_index(None);
    st.current.take();
    st.clear_marks();
    st.status
        .set(crate::i18n::text("findSidebar.searchInTheCurrentFileCanceled").into());
}

pub(in crate::app_shell) type ChooseHit = Rc<dyn Fn(&SearchHit)>;

fn preview_rows(index: &Index, doc: &Document, path: &Path) -> Vec<SearchHit> {
    mapped_rows(index, doc, path, false)
}

// Source anchors for exported rows must not change the index keys used by live find.
pub(in crate::app_shell) fn snapshot_rows(
    s: &Rc<Shell>,
) -> Option<(Rc<Document>, Vec<SearchHit>, bool)> {
    let st = &s.find_panel;
    let doc = target(s)?;
    if !showing(s)
        || st.busy.get()
        || !st.index_ready.get()
        || !valid(s, &doc, st.generation.get())
        || st.query.get() != s.search_query.get()
    {
        return None;
    }
    let index = st.index.borrow().clone()?;
    let path = doc.path.get().unwrap_or_else(|| PathBuf::from(doc.name()));
    let hits = mapped_rows(&index, &doc, &path, true);
    let partial = hits.len() as u64 != index.results.total;
    Some((doc, hits, partial))
}

fn mapped_rows(index: &Index, doc: &Document, path: &Path, export: bool) -> Vec<SearchHit> {
    let text = &index.subject.text;
    let mut rows: Vec<_> = index
        .results
        .previews
        .iter()
        .map(|range| SearchHit::preview(path, text.rope(), range.clone(), None))
        .collect();
    if !doc.displayed_rich() {
        return rows;
    }
    let Ok((snapshot, _)) = doc.source.search_snapshot() else {
        return Vec::new();
    };
    let source = snapshot.body.source();
    let mut resolve = Vec::new();
    let mut indices = Vec::new();
    if export {
        for row in &mut rows {
            row.line = 0;
        }
    }
    let set_location = |row: &mut SearchHit, byte| {
        if export {
            row.source_match = byte..byte;
        }
        let pos = source_position(source, byte);
        row.line = pos.line as usize + 1;
        row.column = pos.column as usize + 1;
    };
    for (i, row) in rows.iter_mut().enumerate() {
        if let Some(hit) = index
            .subject
            .card()
            .and_then(|card| card.card_hit(&row.source_match))
        {
            set_location(row, hit.source_byte);
        } else if let Some(range) = text.view(&row.source_match) {
            indices.push(i);
            resolve.push(range.start);
        }
    }
    if !resolve.is_empty()
        && let Some(bytes) = doc.gate.with_visible_projection(snapshot.revision.0, |p| {
            p.sidebar_source_positions(&resolve)
        })
    {
        for (i, byte) in indices.into_iter().zip(bytes) {
            if let Some(byte) = byte {
                set_location(&mut rows[i], byte);
            }
        }
    }
    if export {
        rows.retain(|row| row.line > 0);
    }
    rows
}

pub(in crate::app_shell) fn sidebar_rows(s: &Rc<Shell>) -> Option<(Vec<SearchHit>, ChooseHit)> {
    let st = &s.find_panel;
    if !showing(s) || !st.index_ready.get() {
        return None;
    }
    let index = st.index.borrow().clone()?;
    let doc = target(s)?;
    let path = doc.path.get().unwrap_or_else(|| PathBuf::from(doc.name()));
    let hits = preview_rows(&index, &doc, &path);
    let weak = Rc::downgrade(s);
    let choose = Rc::new(move |hit: &SearchHit| {
        let Some(s) = weak.upgrade() else { return };
        let st = &s.find_panel;
        if !showing(&s)
            || !active(&s, &doc)
            || !valid(&s, &doc, st.generation.get())
            || !st
                .index
                .borrow()
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &index))
        {
            return;
        }
        let Some(at) = index
            .results
            .previews
            .iter()
            .position(|r| r == &hit.source_match)
        else {
            return;
        };
        present(
            &s,
            &doc,
            Some(Hit {
                ordinal: at as u64 + 1,
                range: hit.source_match.clone(),
            }),
            false,
            true,
        );
        if !index
            .subject
            .card()
            .is_some_and(|card| card.card_hit(&hit.source_match).is_some())
        {
            s.restore_editor_focus();
        }
    });
    Some((hits, choose))
}
