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

/// Refresh an exported result without opening Find, moving either selection,
/// or borrowing the live panel's subject and its transient search scope.
pub(in crate::app_shell) async fn rescan_snapshot(
    doc: Rc<Document>,
    query: String,
    flags: SearchFlags,
    scoped: bool,
    original_revision: u64,
) -> Option<(Vec<SearchHit>, bool)> {
    // The exported descriptor doesn't carry the selection's mapped endpoints.
    // Never silently broaden a scoped search to the entire document.
    if scoped
        || query.is_empty()
        || !doc.editable_body_ready()
        || doc.gate.busy()
        || doc.pending_mode.get().is_some()
    {
        return None;
    }
    let (snapshot, _) = doc.source.search_snapshot().ok()?;
    if snapshot.revision.0 != original_revision {
        return None;
    }
    let rich = doc.displayed_rich();
    let path = doc.path.get();
    let visibility = || {
        (rich && !flags.regex)
            .then(|| frontmatter_card::search_visibility(&doc))
            .flatten()
    };
    let card_state = visibility();
    let card = match card_state {
        Some(state) => Some(card::Request {
            content: Some(frontmatter_card::search_content(&doc, state)?),
            selected_source: None,
        }),
        None => None,
    };
    let root = if rich && !flags.regex {
        Some(doc.gate.find_rich_root()?.0)
    } else {
        None
    };
    let scan = Scan {
        snapshot,
        rich: root,
        card,
        cached: None,
        pattern: Pattern {
            query,
            options: flags.options,
            regex: flags.regex,
            scopes: None,
        },
        anchor: 0,
        previous: false,
        viewport: 0..0,
        select_all: false,
        preview_limit: texzi_search::MAX_PREVIEWS,
    };
    let index = blocking(move || scan.run(&AtomicBool::new(false), |_, _| {}))
        .await
        .ok()?
        .ok()?;
    if doc.gate.busy()
        || doc.pending_mode.get().is_some()
        || doc.displayed_rich() != rich
        || doc.path.get() != path
        || doc.source.search_snapshot().ok()?.0.revision.0 != original_revision
        || visibility() != card_state
    {
        return None;
    }
    let path = path.unwrap_or_else(|| PathBuf::from(doc.name()));
    let hits = mapped_rows(&index, &doc, &path, true);
    let partial = hits.len() as u64 != index.results.total;
    Some((hits, partial))
}

// A decoded YAML value can contain escapes that have no verbatim source
// subrange. Reuse the card's exact, uniquely located field rather than
// assigning a partial hit to the start of its serialized scalar.
fn property_range(
    data: &frontmatter_card::SearchContent,
    source: &texzi_search::Rope,
    hit: &card::CardHit,
    range: &Range<usize>,
) -> Option<Range<usize>> {
    let Some(fields) = &data.segments else {
        let end = hit.source_byte.checked_add(range.len())?;
        return (end <= data.source.end).then_some(hit.source_byte..end);
    };
    let field = fields.iter().find(|f| f.target == hit.target)?;
    let token = source.get_byte_slice(field.source.clone())?;
    let start = if token == field.text.as_str() {
        field.source.start
    } else if token.len_bytes() == field.text.len() + 2
        && token
            .get_byte_slice(1..token.len_bytes() - 1)
            .is_some_and(|t| t == field.text.as_str())
    {
        field.source.start + 1
    } else if hit.within == (0..field.text.len()) {
        return Some(field.source.clone());
    } else {
        return None;
    };
    Some(start + hit.within.start..start + hit.within.end)
}

fn mapped_rows(index: &Index, doc: &Document, path: &Path, export: bool) -> Vec<SearchHit> {
    let text = &index.subject.text;
    let mut rows: Vec<_> = index
        .results
        .previews
        .iter()
        .map(|range| SearchHit::preview(path, text.rope(), range.clone(), None))
        .collect();
    if matches!(&index.subject.text, jobs::Text::Source(_)) {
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
    let card_data = if export && index.subject.card().is_some() {
        frontmatter_card::search_visibility(doc)
            .and_then(|visibility| frontmatter_card::search_content(doc, visibility))
    } else {
        None
    };
    let set_location = |row: &mut SearchHit, bytes: Range<usize>| {
        let pos = source_position(source, bytes.start);
        row.line = pos.line as usize + 1;
        row.column = pos.column as usize + 1;
        if export {
            row.source_match = bytes;
        }
    };
    for (i, row) in rows.iter_mut().enumerate() {
        if let Some(hit) = index
            .subject
            .card()
            .and_then(|card| card.card_hit(&row.source_match))
        {
            if !export {
                set_location(row, hit.source_byte..hit.source_byte);
            } else if let Some(bytes) = card_data
                .as_ref()
                .and_then(|data| property_range(data, source, &hit, &row.source_match))
            {
                set_location(row, bytes);
            }
        } else if let Some(range) = text.view(&row.source_match) {
            indices.push((i, range.clone()));
            resolve.push(range.start);
            if export {
                resolve.push(range.end);
            }
        }
    }
    if !resolve.is_empty() {
        // One ordered pass over the projection, including both hit edges.
        resolve.sort_unstable();
        resolve.dedup();
        let _ = doc.gate.with_visible_projection(snapshot.revision.0, |p| {
            let bytes = p.sidebar_source_positions(&resolve);
            let at = |pos: usize| bytes[resolve.binary_search(&pos).ok()?];
            for (i, range) in indices {
                let Some(start) = at(range.start) else {
                    continue;
                };
                let row = &mut rows[i];
                if !export {
                    set_location(row, start..start);
                    continue;
                }
                let Some(mut end) = at(range.end) else {
                    continue;
                };
                if end <= start {
                    continue;
                }
                // The right-biased caret after emphasis can include closing
                // delimiters. Prefer the exact visible bytes only if their
                // end independently maps back to the same rich boundary.
                let literal_end = start.saturating_add(row.source_match.len());
                if literal_end < end
                    && source
                        .get_byte_slice(start..literal_end)
                        .is_some_and(|part| {
                            part == text.rope().byte_slice(row.source_match.clone())
                        })
                    && p.rich_position(literal_end) == Some(range.end)
                {
                    end = literal_end;
                }
                set_location(row, start..end);
            }
        });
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

#[cfg(test)]
mod export_tests {
    use super::*;
    use nsh_core::{ApproxTextEngine, Core, Size, element::Root};

    #[component]
    fn ExportFixture() -> impl IntoElement {
        let shell = Shell::new();
        let raw = "甲 **正文** 后\n\n正文。";
        for rich in [false, true] {
            let doc = shell.add_with_mode(
                NativeView::fixture(raw),
                Some(PathBuf::from(if rich { "visible.md" } else { "plain.txt" })),
                Some(rich),
            );
            assert_eq!(doc.displayed_rich(), rich);
            let snapshot = doc.source.search_snapshot().unwrap().0;
            let scan = Scan {
                snapshot,
                rich: rich.then(|| doc.gate.find_rich_root().unwrap().0),
                card: None,
                cached: None,
                pattern: Pattern {
                    query: "正文".into(),
                    options: Options::default(),
                    regex: false,
                    scopes: None,
                },
                anchor: 0,
                previous: false,
                viewport: 0..0,
                select_all: false,
                preview_limit: texzi_search::MAX_PREVIEWS,
            };
            let index = scan.run(&AtomicBool::new(false), |_, _| {}).unwrap();
            let path = doc.path.get().unwrap();
            let hits = mapped_rows(&index, &doc, &path, true);
            assert_eq!(
                hits.iter()
                    .map(|r| r.source_match.clone())
                    .collect::<Vec<_>>(),
                raw.match_indices("正文")
                    .map(|(i, m)| i..i + m.len())
                    .collect::<Vec<_>>()
            );
            let previews = preview_rows(&index, &doc, &path);
            assert_eq!(
                previews
                    .iter()
                    .map(|r| r.source_match.clone())
                    .collect::<Vec<_>>(),
                index.results.previews
            );
            assert!(!doc.source.is_dirty().unwrap());
        }
        nsh_core::prelude::view()
    }

    #[test]
    fn exported_ranges_preserve_source_and_do_not_rekey_live_rich_hits() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(720.), px(540.)));
        core.mount_root(&Root::new::<ExportFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
    }

    #[test]
    fn yaml_quoted_and_decoded_fields_do_not_guess_a_byte_offset() {
        use frontmatter_card::{SearchContent, SearchSegment, SearchTarget};
        let target = SearchTarget::Scalar(0);
        let source = texzi_search::Rope::from_str(r#"a: "甲乙""#);
        let mut data = SearchContent {
            source: 0..11,
            segments: Some(vec![SearchSegment {
                target,
                text: "甲乙".into(),
                source: 3..11,
            }]),
        };
        let hit = card::CardHit {
            target,
            within: 3..6,
            source_byte: 7,
        };
        assert_eq!(property_range(&data, &source, &hit, &(5..8)), Some(7..10));
        data.segments.as_mut().unwrap()[0].text = "甲丙".into();
        assert_eq!(property_range(&data, &source, &hit, &(5..8)), None);
    }
}
