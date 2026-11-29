//! File mode of the sidebar shares the editor's search engine, but owns its
//! query and scope separately from the floating Ctrl+F panel.
use super::*;

type SavedScope = (std::rc::Weak<Document>, Rc<RefCell<SearchScope>>);
pub(super) struct LocalSession {
    pub query: String,
    pub flags: SearchFlags,
    pub scoped: bool,
    pub last_scope: Option<SavedScope>,
}

pub(super) fn showing(s: &Shell) -> bool {
    s.panel.get() == "folder" && s.root.with(Option::is_none)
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
    } else if was {
        refresh(s, Intent::Count, true);
    }
}

pub(in crate::app_shell) fn sidebar_submit(s: &Rc<Shell>) {
    if showing(s) && !s.find_panel.editing() {
        refresh(s, Intent::Count, false);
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
        return (false, false, "没有活动文件".into());
    };
    if !doc.editable_body_ready() {
        return (false, false, "只读分页未加载全文，无法搜索整个文件".into());
    }
    (
        st.scoped.get(),
        st.has_scope.get(),
        if !st.has_scope.get() && !st.scoped.get() {
            format!(
                "{} · {} · 先选正文可限定选区",
                doc.name(),
                st.scope_summary(&doc)
            )
        } else {
            format!("{} · {}", doc.name(), st.scope_summary(&doc))
        },
    )
}

pub(in crate::app_shell) fn sidebar_pending(s: &Shell) -> (bool, String) {
    (s.find_panel.busy.get(), s.find_panel.status.get())
}

pub(in crate::app_shell) fn sidebar_cancel(s: &Shell) {
    let st = &s.find_panel;
    st.supersede();
    st.retire_query();
    st.set_index(None);
    st.current.take();
    st.clear_marks();
    st.status.set("已取消当前文件搜索".into());
}

pub(in crate::app_shell) type ChooseHit = Rc<dyn Fn(&SearchHit)>;
pub(in crate::app_shell) fn sidebar_rows(s: &Rc<Shell>) -> Option<(Vec<SearchHit>, ChooseHit)> {
    let st = &s.find_panel;
    if !showing(s) || !st.index_ready.get() {
        return None;
    }
    let index = st.index.borrow().clone()?;
    let doc = target(s)?;
    let path = doc.path.get().unwrap_or_else(|| PathBuf::from(doc.name()));
    let hits = index
        .results
        .previews
        .iter()
        .map(|r| SearchHit::preview(&path, index.subject.text.rope(), r.clone(), None))
        .collect();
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
        s.restore_editor_focus();
    });
    Some((hits, choose))
}
