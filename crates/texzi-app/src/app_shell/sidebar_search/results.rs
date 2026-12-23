use super::*;
use crate::i18n::text as tr;
use nsh_base::editor::{
    EditorDecoration, EditorPosition, EditorRange, EditorTextPressEvent, editor,
};
use nsh_core::element::{ClipboardWrite, set_clipboard};

pub(in crate::app_shell) struct State {
    pub(in crate::app_shell) active: Signal<Option<u64>>,
    tabs: Signal<Vec<Rc<Page>>>,
    reference: ComponentRef<Editor>,
    next: Cell<u64>,
    remembered: RefCell<Option<Page>>,
}
impl State {
    pub(in crate::app_shell) fn new() -> Self {
        Self {
            active: signal(None),
            tabs: signal(vec![]),
            reference: component_ref::<Editor>(),
            next: Cell::new(1),
            remembered: RefCell::new(None),
        }
    }
    pub(in crate::app_shell) fn ids(&self) -> Vec<u64> {
        self.tabs.with(|tabs| tabs.iter().map(|p| p.id).collect())
    }
    pub(in crate::app_shell) fn focus(&self) {
        if let Some(api) = self.reference.api::<EditorApi>() {
            api.focus();
        }
    }
    fn get(&self, id: u64) -> Option<Rc<Page>> {
        self.tabs
            .with(|tabs| tabs.iter().find(|p| p.id == id).cloned())
    }
}
#[derive(PartialEq)]
struct Page {
    id: u64,
    root: Option<PathBuf>,
    query: String,
    flags: Flags,
    rules: crate::quick_open::FolderRules,
    description: String,
    summary: String,
    hits: Vec<SearchHit>,
    dirty: bool,
    local: Option<(u64, u64, bool, bool)>,
}
impl FileStamp {
    pub(super) fn capture_lines(&mut self, rope: &Rope, ranges: &[Range<usize>]) {
        for r in ranges {
            let i = rope.byte_to_line(r.start);
            self.lines.entry(i + 1).or_insert_with(|| {
                let start = rope.line_to_byte(i);
                let content = rope.line(i).to_string();
                let text = content.strip_suffix('\n').unwrap_or(&content);
                (start..start + text.len(), Arc::from(text))
            });
        }
    }
}
fn line(hit: &SearchHit) -> Option<&(Range<usize>, Arc<str>)> {
    hit.stamp.as_ref()?.lines.get(&hit.line)
}
impl Page {
    fn rows(&self) -> impl Iterator<Item = &SearchHit> {
        let mut seen = BTreeSet::new();
        self.hits
            .iter()
            .filter(move |h| seen.insert((&h.path, h.line)))
    }
    fn title(&self) -> String {
        format!("{} · {}", tr("resultsDoc.title"), self.query)
    }
    fn file(&self, h: &SearchHit) -> String {
        let name = self
            .root
            .as_ref()
            .and_then(|root| h.path.strip_prefix(root).ok())
            .unwrap_or(&h.path);
        let draft = self.dirty || h.stamp.as_ref().is_some_and(|st| st.dirty_at_capture);
        if draft {
            format!("{} · {}", display_path(name), tr("resultsDoc.draft"))
        } else {
            display_path(name)
        }
    }
    fn plain(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("{}\n{}\n", self.title(), self.description);
        let mut last = None;
        for h in self.rows() {
            if last != Some(&h.path) {
                let _ = writeln!(out, "\n{}", self.file(h));
                last = Some(&h.path);
            }
            if let Some((_, body)) = line(h) {
                let _ = writeln!(out, "{}  {}", h.line, body);
            }
        }
        out
    }
    fn collect(&self) -> Vec<collect::Hit> {
        self.rows()
            .filter_map(|h| {
                let (range, body) = line(h)?;
                let draft = h.stamp.as_ref()?.draft;
                Some(collect::Hit {
                    raw_digest: h.stamp.as_ref()?.raw_digest,
                    path: h.path.is_absolute().then(|| h.path.clone()),
                    doc: draft.map(|v| v.0),
                    revision: draft.map(|v| v.1),
                    range: range.clone(),
                    text: body.to_string(),
                })
            })
            .collect()
    }
}
fn folder_summary(status: &SearchStatus) -> String {
    format!("{} · {}", status.summary, status.counts)
}

fn local_summary(hits: usize, partial: bool, scoped: bool) -> String {
    let scope = tr(if scoped {
        "compare.selection"
    } else {
        "search.currentFile"
    });
    let completion = tr(if partial {
        "folderSearch.partial"
    } else {
        "folderSearch.searchComplete"
    });
    let counts = crate::i18n::format(
        "folderSearch.summary",
        &[("completion", &completion), ("count", &hits)],
    );
    format!("{scope} · {counts}")
}

fn describe(
    root: &Path,
    flags: Flags,
    rules: &crate::quick_open::FolderRules,
    n: &SearchStatus,
) -> String {
    format!(
        "{} · {} · {} {} · {} {} {} {}",
        crate::i18n::format("spotlight.scope", &[("label", &display_path(root))]),
        flags.description(),
        tr("resultsDoc.exclude"),
        rules.exclude_globs.join(", "),
        n.summary,
        n.counts,
        n.budget,
        if n.limited {
            tr("resultsDoc.partial")
        } else {
            ""
        }
    )
}
fn capture(s: &Rc<Shell>, id: u64) -> Option<Page> {
    let query = s.search_query.get();
    let flags = s.search_flags.get();
    if query.is_empty() || s.search_composing.get() {
        return None;
    }
    let mut page = if folder_current(s) && !s.searching.get() {
        let root = s.root.get()?;
        let rules = s.search_rules.get();
        Page {
            id,
            description: describe(&root, flags, &rules, &s.search_notice.get()),
            summary: folder_summary(&s.search_notice.get()),
            root: Some(root),
            query,
            flags,
            rules,
            hits: s.hits.get(),
            dirty: false,
            local: None,
        }
    } else {
        let (doc, mut hits, partial) = find_panel::snapshot_rows(s)?;
        let (snapshot, _) = doc.source.search_snapshot().ok()?;
        let rope = snapshot.body.source();
        let mut stamp = FileStamp::new(rope);
        stamp.draft = Some((doc.id, snapshot.revision.0));
        stamp.capture_lines(
            rope,
            &hits
                .iter()
                .map(|h| h.source_match.clone())
                .collect::<Vec<_>>(),
        );
        let stamp = Arc::new(stamp);
        for h in &mut hits {
            h.stamp = Some(stamp.clone());
        }
        Page {
            id,
            summary: local_summary(hits.len(), partial, find_panel::sidebar_scope(s).0),
            description: format!(
                "{} · {} {}",
                find_panel::sidebar_scope(s).2,
                flags.description(),
                if partial {
                    tr("resultsDoc.partial")
                } else {
                    ""
                }
            ),
            root: None,
            query,
            flags,
            rules: Default::default(),
            hits,
            dirty: doc.source.is_dirty().ok()?,
            local: Some((
                doc.id,
                snapshot.revision.0,
                doc.displayed_rich(),
                find_panel::sidebar_scope(s).0,
            )),
        }
    };
    if page.hits.is_empty() || page.hits.iter().any(|h| line(h).is_none()) {
        return None;
    }
    page.hits
        .sort_by(|a, b| (&a.path, a.source_match.start).cmp(&(&b.path, b.source_match.start)));
    Some(page)
}
fn select(s: &Rc<Shell>, id: u64) {
    if s.modal.get()
        || s.handoff_pending.get()
        || s.current().is_some_and(|d| d.gate.busy())
        || s.results.get(id).is_none()
    {
        return;
    }
    s.leave_editor_document(None);
    s.show_documents();
    s.results.active.set(Some(id));
}
pub(in crate::app_shell) fn collect_active(s: &Rc<Shell>) -> bool {
    let Some(id) = s.results.active.get() else {
        return false;
    };
    if let Some(page) = s.results.get(id) {
        collect::results(s, page.collect());
    }
    true
}
pub(in crate::app_shell) fn open(s: &Rc<Shell>) {
    let id = s.results.next.get();
    let Some(page) = capture(s, id) else {
        s.notice.set(tr("resultsDoc.empty").into());
        return;
    };
    publish(s, page);
}
pub(in crate::app_shell) fn remember_search(s: &Rc<Shell>) {
    s.results
        .remembered
        .replace(if s.panel.get_untracked() == "folder" {
            capture(s, 0)
        } else {
            None
        });
}
pub(in crate::app_shell) fn open_remembered(s: &Rc<Shell>) {
    if let Some(page) = s.results.remembered.take() {
        publish(s, page);
    } else {
        open(s);
    }
}
fn publish(s: &Rc<Shell>, mut page: Page) {
    let id = s.results.next.get();
    page.id = id;
    s.results.next.set(id + 1);
    s.results.tabs.update(|tabs| tabs.push(Rc::new(page)));
    select(s, id);
}
pub(in crate::app_shell) fn close(s: &Rc<Shell>, id: u64) {
    if s.results.active.get() == Some(id) {
        s.show_documents();
        s.restore_editor_focus();
    }
    s.results.tabs.update(|tabs| tabs.retain(|p| p.id != id));
}
fn refresh(s: &Rc<Shell>, old: &Rc<Page>) {
    let Some(root) = old.root.clone() else {
        let old = old.clone();
        let weak = Rc::downgrade(s);
        s.owner.run(|| {
            spawn(async move {
                let Some(s) = weak.upgrade() else {
                    return;
                };
                if let Some(page) = refresh_local(&s, &old).await {
                    replace_page(&s, &old, page);
                } else {
                    s.notice.set(tr("resultsDoc.stale").into());
                }
            })
        });
        return;
    };
    if s.root.get().as_ref() != Some(&root) || s.settings.folder_rules(&root) != old.rules {
        s.notice.set(tr("resultsDoc.stale").into());
        return;
    }
    let drafts = replace::drafts::capture(s, &root);
    let weak = Rc::downgrade(s);
    let old = old.clone();
    let flags = old.flags;
    let query = old.query.clone();
    let rules = old.rules.clone();
    let base = root.clone();
    s.owner.run(|| {
        spawn(async move {
            let report = blocking(move || {
                scan_documents(
                    base,
                    query,
                    flags,
                    Arc::new(AtomicBool::new(false)),
                    rules,
                    None,
                    drafts,
                )
            })
            .await;
            let Some(s) = weak.upgrade() else {
                return;
            };
            let Ok(r) = report else {
                s.notice.set(tr("resultsDoc.stale").into());
                return;
            };
            if r.cancelled
                || r.failure.is_some()
                || s.root.get().as_ref() != Some(&root)
                || s.settings.folder_rules(&root) != old.rules
            {
                s.notice.set(tr("resultsDoc.stale").into());
                return;
            }
            let status = r.status();
            let description = describe(&root, flags, &old.rules, &status);
            replace_page(
                &s,
                &old,
                Page {
                    id: old.id,
                    root: Some(root),
                    query: old.query.clone(),
                    flags,
                    rules: old.rules.clone(),
                    hits: r.hits,
                    description,
                    summary: folder_summary(&status),
                    dirty: false,
                    local: None,
                },
            );
        })
    });
}
async fn refresh_local(s: &Rc<Shell>, old: &Page) -> Option<Page> {
    let (id, previous, rich, scoped) = old.local?;
    let doc = s.docs.with(|ds| ds.iter().find(|d| d.id == id).cloned())?;
    let (snap, _) = doc.source.search_snapshot().ok()?;
    let dirty = doc.source.is_dirty().ok()?;
    if doc.displayed_rich() != rich || doc.gate.busy() {
        return None;
    }
    let (mut hits, partial) = if scoped {
        // Do not broaden an original selection after a source edit.
        if snap.revision.0 != previous {
            return None;
        }
        (old.hits.clone(), false)
    } else {
        find_panel::rescan_snapshot(
            doc.clone(),
            old.query.clone(),
            old.flags,
            false,
            snap.revision.0,
        )
        .await?
    };
    if !s.docs.with(|ds| ds.iter().any(|d| Rc::ptr_eq(d, &doc)))
        || doc.displayed_rich() != rich
        || doc.source.search_snapshot().ok()?.0.revision != snap.revision
    {
        return None;
    }
    let rope = snap.body.source();
    let mut stamp = FileStamp::new(rope);
    stamp.draft = Some((id, snap.revision.0));
    stamp.capture_lines(
        rope,
        &hits
            .iter()
            .map(|h| h.source_match.clone())
            .collect::<Vec<_>>(),
    );
    let stamp = Arc::new(stamp);
    for h in &mut hits {
        h.stamp = Some(stamp.clone());
        line(h)?;
    }
    Some(Page {
        id: old.id,
        root: None,
        query: old.query.clone(),
        flags: old.flags,
        rules: Default::default(),
        summary: if scoped {
            old.summary.clone()
        } else {
            local_summary(hits.len(), partial, false)
        },
        description: if scoped {
            old.description.clone()
        } else {
            format!(
                "{} · {} {}",
                doc.name(),
                old.flags.description(),
                if partial {
                    tr("resultsDoc.partial")
                } else {
                    ""
                }
            )
        },
        hits,
        dirty,
        local: Some((id, snap.revision.0, rich, scoped)),
    })
}

fn replace_page(s: &Shell, old: &Rc<Page>, new: Page) {
    s.results.tabs.update(|tabs| {
        if let Some(p) = tabs.iter_mut().find(|p| Rc::ptr_eq(p, old)) {
            *p = Rc::new(new);
        }
    });
}
fn copy(s: &Shell, payload: String) {
    let notice = s.notice;
    s.owner.run(|| {
        spawn(async move {
            if !matches!(set_clipboard(payload).await, ClipboardWrite::Written) {
                notice.set(tr("resultsDoc.failed").into());
            }
        })
    });
}
pub(in crate::app_shell) fn actions(s: Rc<Shell>) -> View {
    let open_doc = s.clone();
    view()
        .flex_row()
        .gap(px(6.))
        .child(
            icon_button(
                "search-to-doc",
                tr("command.texzi.find.openResultsAsDocument"),
                28.,
                16.,
            )
            .on_press(move |_: &()| open_doc.run("texzi.find.openResultsAsDocument")),
        )
        .child(
            icon_button("blitz-collect", tr("command.texzi.blitz.collect"), 28., 16.).on_press(
                move |_: &()| {
                    if let Some(page) = capture(&s, 0) {
                        collect::results(&s, page.collect())
                    } else {
                        s.notice.set(tr("resultsDoc.empty").into())
                    }
                },
            ),
        )
}
pub(in crate::app_shell) fn tab(s: Rc<Shell>, id: u64, shelf: bool) -> View {
    let open = s.clone();
    let active = s.results.active;
    let title = s.results.get(id).map(|p| p.title()).unwrap_or_default();
    let here = element_ref();
    if !shelf {
        tab_drag::reveal_when_active(&s, here, move || active.get() == Some(id));
    }
    let tab = view()
        .element_ref(&here)
        .flex_row()
        .items_center()
        .h(px(32.))
        .flex_shrink_0();
    (if shelf { tab.w_full() } else { tab.w(px(166.)) })
        .bg(move || {
            if active.get() == Some(id) {
                color("selected-bg")
            } else {
                color("paper-subtle")
            }
        })
        .child(
            nsh_base::button()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(5.))
                .pl(px(6.))
                .overflow_hidden()
                .accessibility_label(title.clone())
                .selected(move || active.get() == Some(id))
                .child(shell_glyph("search-to-doc", 15.).flex_shrink_0())
                .child(text(title).flex_1().min_w(px(0.)).truncate())
                .on_press(move |_: &()| select(&open, id)),
        )
        .child(
            icon_button("close", tr("resultsDoc.close"), 24., 13.)
                .on_press(move |_: &()| close(&s, id)),
        )
}
pub(in crate::app_shell) fn body(s: Rc<Shell>, id: u64) -> View {
    let reference = s.results.reference;
    with_editor(s, id, reference)
}

fn tool(label: &'static str) -> nsh_base::ButtonElement {
    view::folder_search_button(label, false)
        .accessibility_label(label)
        .border_color(|| color("seam-strong"))
        .bg(|| color("paper"))
}

fn tools() -> View {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .min_w(px(0.))
}

fn step_button(
    s: &Rc<Shell>,
    page: &Rc<Page>,
    listing: &Rc<Listing>,
    reference: ComponentRef<Editor>,
    previous: bool,
) -> nsh_base::ButtonElement {
    let s = s.clone();
    let page = page.clone();
    let listing = listing.clone();
    tool(tr(if previous {
        "find.previous"
    } else {
        "find.next"
    }))
    .test_id(if previous {
        "texzi.results.previous"
    } else {
        "texzi.results.next"
    })
    .accessibility_label(tr(if previous {
        "command.texzi.find.previous"
    } else {
        "command.texzi.find.next"
    }))
    .disabled(listing.marks.is_empty())
    .on_press(move |_: &()| {
        if s.results.active.get() != Some(page.id)
            || !s
                .results
                .get(page.id)
                .is_some_and(|p| Rc::ptr_eq(&p, &page))
            || s.modal.get()
            || s.handoff_pending.get()
        {
            return;
        }
        if let Some(api) = reference.api::<EditorApi>() {
            let at = api.selections().last().map(|sel| sel.head);
            if let Some(range) = listing.step(at, previous) {
                // Keep the caret on the hit start so Enter always uses
                // this hit even when an adjacent match starts at its end.
                api.set_selections(vec![nsh_base::editor::EditorSelection::new(
                    range.end,
                    range.start,
                )]);
                api.focus();
                api.reveal_position(range.start, true);
            }
        }
    })
}

fn with_editor(s: Rc<Shell>, id: u64, reference: ComponentRef<Editor>) -> View {
    let content = view()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .p(px(8.))
        .bg(|| color("paper"))
        .text_color(|| color("ink-1"))
        .gap(px(8.));
    let Some(page) = s.results.get(id) else {
        return content;
    };
    let refresh_s = s.clone();
    let refresh_p = page.clone();
    let copy_s = s.clone();
    let copy_p = page.clone();
    let edit = s.clone();
    let editable = page.clone();
    let gather = s.clone();
    let collected = page.clone();
    let listing = Rc::new(Listing::from_page(&page));
    let focused = signal(false);
    let select_text = signal(false);
    let wrap = signal(false);
    let details = signal(false);
    let selected = s.clone();
    let full = page.clone();
    let title = format!("{} · {}", tr("resultsDoc.heading"), page.query);
    let scope = page
        .root
        .as_ref()
        .and_then(|root| root.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let summary = scope.map_or_else(
        || page.summary.clone(),
        |name| format!("{name} · {}", page.summary),
    );
    let header = view()
        .test_id("texzi.results.header")
        .min_w(px(0.))
        .gap(px(6.))
        .px(px(10.))
        .py(px(8.))
        .bg(|| color("paper-subtle"))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(shell_glyph("search-to-doc", 16.))
                .child(
                    text(title.clone())
                        .label(title)
                        .accessible(true)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w(px(0.))
                        .truncate(),
                )
                .child(
                    text(tr("resultsDoc.snapshot"))
                        .test_id("texzi.results.snapshot")
                        .text_size(px(font_size("meta")))
                        .bg(|| color("selected-bg"))
                        .text_color(|| color("selected-text"))
                        .rounded(px(7.))
                        .px(px(6.))
                        .py(px(3.))
                        .flex_shrink_0(),
                )
                .child(
                    tool(tr("shell.details"))
                        .test_id("texzi.results.details")
                        .selected(move || details.get())
                        .style_when(
                            move || details.get(),
                            |style| {
                                style
                                    .bg(|| color("selected-bg"))
                                    .text_color(|| color("selected-text"))
                            },
                        )
                        .on_press(move |_: &()| details.update(|v| *v = !*v)),
                ),
        )
        .child(
            text(summary.clone())
                .test_id("texzi.results.summary")
                .label(summary)
                .accessible(true)
                .text_color(secondary_foreground)
                .text_size(px(font_size("meta")))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail),
        )
        .child(when(
            move || details.get(),
            move || {
                let description = format!("{}\n{}", full.title(), full.description);
                text(description.clone())
                    .test_id("texzi.results.description")
                    .label(description)
                    .accessible(true)
                    .text_size(px(font_size("meta")))
                    .text_color(secondary_foreground)
            },
        ));
    let document_tools = tools()
        .child(
            tool(tr("resultsDoc.refresh")).on_press(move |_: &()| refresh(&refresh_s, &refresh_p)),
        )
        .child(tool(tr("resultsDoc.copy")).on_press(move |_: &()| copy(&copy_s, copy_p.plain())))
        .child(
            view::folder_search_button(tr("resultsDoc.edit"), true)
                .accessibility_label(tr("resultsDoc.edit"))
                .on_press(
                    move |_: &()| match collect::independent(&edit, &editable.plain()) {
                        Ok(source) => {
                            edit.add_with_mode(source, None, Some(false));
                        }
                        Err(e) => edit.notice.set(e),
                    },
                ),
        )
        .child(
            icon_button("blitz-collect", tr("command.texzi.blitz.collect"), 30., 16.)
                .border(border_width)
                .border_color(|| color("seam-strong"))
                .bg(|| color("paper"))
                .on_press(move |_: &()| collect::results(&gather, collected.collect())),
        );
    let navigation = tools()
        .child(step_button(&s, &page, &listing, reference, true))
        .child(step_button(&s, &page, &listing, reference, false))
        .child(
            tool(tr("command.texzi.editor.toggleWrap"))
                .test_id("texzi.results.wrap")
                .selected(move || wrap.get())
                .style_when(
                    move || wrap.get(),
                    |style| {
                        style
                            .bg(|| color("selected-bg"))
                            .text_color(|| color("selected-text"))
                    },
                )
                .on_press(move |_: &()| wrap.update(|v| *v = !*v)),
        )
        .child(
            view::search_action(false)
                .border_color(|| color("seam-strong"))
                .bg(|| color("paper"))
                .selected(move || select_text.get())
                .style_when(
                    move || select_text.get(),
                    |style| {
                        style
                            .bg(|| color("selected-bg"))
                            .text_color(|| color("selected-text"))
                    },
                )
                .child(
                    text(move || {
                        tr(if select_text.get() {
                            "resultsDoc.navigate"
                        } else {
                            "resultsDoc.select"
                        })
                    })
                    .text_size(px(font_size("meta"))),
                )
                .on_press(move |_: &()| select_text.update(|v| *v = !*v)),
        )
        .child(
            tool(tr("resultsDoc.copySelection")).on_press(move |_: &()| {
                if let Some(api) = reference.api::<EditorApi>() {
                    let selection = api.selected_text();
                    if !selection.is_empty() {
                        copy(&selected, selection);
                    }
                }
            }),
        );
    let content = content.child(
        scroll()
            .test_id("texzi.results.controls")
            .w_full()
            .max_h(relative(0.58))
            .min_h(px(0.))
            .child(
                view()
                    .w_full()
                    .min_w(px(0.))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .border(border_width)
                    .border_color(|| color("seam-strong"))
                    .bg(|| color("paper"))
                    .child(header)
                    .child(
                        view()
                            .test_id("texzi.results.tools")
                            .border_t(border_width)
                            .border_color(|| color("seam"))
                            .p(px(9.))
                            .gap(px(6.))
                            .child(document_tools)
                            .child(navigation),
                    ),
            ),
    );
    let via_key = listing.clone();
    let keys = s.clone();
    let key_page = page.clone();
    // The embedded editor normally consumes Enter as Newline even in a
    // read-only view. Reserve it only for the focused result buffer.
    effect(move || {
        if !focused.get() || keys.results.active.get() != Some(id) {
            return;
        }
        let (listing, shell, page) = (via_key.clone(), keys.clone(), key_page.clone());
        on_key_with(
            "enter",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                for_focus: true,
                ..Default::default()
            },
            move |_| {
                if focused.get()
                    && !shell.modal.get()
                    && !shell.handoff_pending.get()
                    && let Some(api) = reference.api::<EditorApi>()
                    && let Some(sel) = api.selections().last()
                {
                    listing.jump(&shell, &page, sel.head);
                }
            },
        );
    });
    let marks = listing
        .structure
        .iter()
        .chain(&listing.marks)
        .cloned()
        .collect::<Vec<_>>();
    let raw = listing.text.clone();
    let labels = listing.clone();
    let sources = page.clone();
    let visible = signal(None);
    content.child(
        view()
            .test_id("texzi.results.paper")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .rounded(px(10.))
            .border(border_width)
            .border_color(|| color("seam-strong"))
            .bg(|| color("paper"))
            .overflow_hidden()
            .child(
                editor()
                    .component_ref(&reference)
                    .application_shortcuts(vec!["enter".into()])
                    .on_focus(move |_: &()| focused.set(true))
                    .on_blur(move |_: &()| focused.set(false))
                    .read_only(true)
                    .soft_wrap(move || wrap.get())
                    .viewport_feedback(true)
                    .on_viewport_change(move |range: &EditorRange| visible.set(Some(*range)))
                    .line_numbers(false)
                    .line_height(px(25.))
                    .accessibility_label(tr("resultsDoc.title"))
                    .value(Some(raw.into()))
                    .decorations(move || marks.clone())
                    .on_text_press(move |event: &EditorTextPressEvent| {
                        if !select_text.get() && event.clicks == 1 {
                            listing.jump(&s, &page, event.position);
                        }
                    })
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.)),
            )
            .child(dynamic(move || {
                labels.group_counts(reference, visible.get(), &sources, wrap.get())
            })),
    )
}

// Only the rendered copy uses UTF-16 coordinates. The targets retain exact source bytes.
struct Listing {
    text: String,
    marks: Vec<EditorDecoration>,
    structure: Vec<EditorDecoration>,
    groups: Vec<(EditorRange, usize, Range<usize>, bool)>,
    rows: BTreeMap<u32, Vec<(Range<u32>, usize)>>,
}
impl Listing {
    fn from_page(page: &Page) -> Self {
        let mut body = String::new();
        let mut marks = Vec::new();
        let mut structure = Vec::new();
        let mut groups = Vec::new();
        let mut rows = BTreeMap::<u32, Vec<_>>::new();
        let mut last = None;
        let mut row = 0;
        let mut prefix = 0;
        for (i, hit) in page.hits.iter().enumerate() {
            let Some((range, content)) = line(hit) else {
                continue;
            };
            if last != Some((&hit.path, hit.line)) {
                if last.is_none_or(|(p, _)| p != &hit.path) {
                    if !body.is_empty() {
                        body.push('\n');
                        row += 1;
                    }
                    // Display-only metadata never enters plain(), the source
                    // ranges or the hit index. Keep each filename on one row.
                    let mut heading = page.file(hit).replace(['\r', '\n'], " ");
                    let dirty =
                        page.dirty || hit.stamp.as_ref().is_some_and(|st| st.dirty_at_capture);
                    if !dirty {
                        let source = if hit.stamp.as_ref().is_some_and(|st| st.draft.is_some()) {
                            "savestatus.saved"
                        } else {
                            "collect.disk"
                        };
                        heading.push_str(" · ");
                        heading.push_str(tr(source));
                    }
                    let mut group = EditorDecoration::default();
                    group.range = EditorRange::new(
                        EditorPosition::new(row, 0),
                        EditorPosition::new(row, heading.encode_utf16().count() as u32),
                    );
                    group.line_class = Some("bg-(--surface-recessed)".into());
                    group.class = Some("font-semibold text-(--ink-1)".into());
                    groups.push((
                        group.range,
                        0usize,
                        body.len()..body.len() + heading.len(),
                        dirty,
                    ));
                    let end = group.range.end;
                    structure.push(group);
                    if dirty {
                        let mut draft = EditorDecoration::default();
                        draft.range = EditorRange::new(
                            EditorPosition::new(
                                row,
                                end.column - tr("resultsDoc.draft").encode_utf16().count() as u32,
                            ),
                            end,
                        );
                        draft.class =
                            Some("text-(--warning-fg) bg-(--apricot-soft) font-semibold".into());
                        structure.push(draft);
                    }
                    body.push_str(&heading);
                    body.push('\n');
                    row += 1;
                }
                if last.is_some_and(|(p, _)| p == &hit.path) {
                    body.push('\n');
                    row += 1;
                }
                let label = format!("{}  ", hit.line);
                prefix = label.len() as u32;
                let mut number = EditorDecoration::default();
                number.range = EditorRange::new(
                    EditorPosition::new(row, 0),
                    EditorPosition::new(row, prefix),
                );
                number.class = Some("bg-(--paper-subtle) text-(--number-readable)".into());
                structure.push(number);
                body.push_str(&label);
                body.push_str(content);
                last = Some((&hit.path, hit.line));
            }
            if let Some((_, count, ..)) = groups.last_mut() {
                *count += 1;
            }
            let column = |byte: usize| {
                prefix
                    + content[..byte.clamp(range.start, range.end) - range.start]
                        .encode_utf16()
                        .count() as u32
            };
            let start = column(hit.source_match.start);
            let end = column(hit.source_match.end);
            rows.entry(row).or_default().push((start..end, i));
            let mut d = EditorDecoration::default();
            d.range = EditorRange::new(
                EditorPosition::new(row, start),
                EditorPosition::new(row, end),
            );
            d.class =
                Some("bg-(--apricot-soft) underline decoration-(--apricot) decoration-1".into());
            if start == end {
                d.outline_color = Some(crate::origami::current_color("apricot"));
            }
            marks.push(d);
        }
        Self {
            text: body,
            marks,
            structure,
            groups,
            rows,
        }
    }
    // These labels live outside the selectable text. Only draw in actual
    // free space on the same measured header row, never over a wrapped name.
    fn group_counts(
        &self,
        reference: ComponentRef<Editor>,
        visible: Option<EditorRange>,
        page: &Page,
        wrap: bool,
    ) -> View {
        let mut layer = view()
            .absolute()
            .inset(px(0.))
            .overflow_hidden()
            .pointer_events(PointerEvents::None)
            .accessible(false);
        let (Some(visible), Some(api)) = (visible, reference.api::<EditorApi>()) else {
            return layer;
        };
        let (Some((_, height)), Some((left, right))) =
            (api.caret_viewport_bounds(), api.text_viewport_span())
        else {
            return layer;
        };
        // caret_viewport_bounds tracks both scroll axes. Only paint into
        // empty space, keeping the selectable editor and all offsets intact.
        let shifted = !wrap && api.scroll_offset().x.0 > 0.;
        if shifted && left >= 20. {
            for (&row, hits) in self.rows.range(visible.start.line..=visible.end.line) {
                let Some(hit) = hits.first().and_then(|(_, i)| page.hits.get(*i)) else {
                    continue;
                };
                let number = hit.line.to_string();
                let point = EditorPosition::new(row, number.len() as u32);
                let Some(pos) = api
                    .range_bounds(EditorRange::new(point, point))
                    .into_iter()
                    .next()
                else {
                    continue;
                };
                let b = pos.bounds;
                if b.origin.x.0 > left
                    || b.origin.y.0 < 0.
                    || b.origin.y.0 + b.size.height.0 > height
                {
                    continue;
                }
                layer = layer.child(
                    view()
                        .test_id("texzi.results.pinnedNumber")
                        .absolute()
                        .left(px(1.))
                        .w(px(left - 4.))
                        .top(b.origin.y)
                        .h(b.size.height)
                        .items_end()
                        .justify_center()
                        .overflow_hidden()
                        .child(
                            text(number)
                                .text_size(px(font_size("meta")))
                                .text_color(|| color("number-readable"))
                                .number_of_lines(1),
                        ),
                );
            }
        }
        for (range, count, bytes, dirty) in &self.groups {
            let (range, count) = (*range, *count);
            if !(visible.start.line..=visible.end.line).contains(&range.start.line) {
                continue;
            }
            let boxes = api.range_bounds(range);
            let Some(first) = boxes.first() else { continue };
            let top = first.bounds.origin.y;
            let h = first.bounds.size.height;
            if top.0 < 0. || top.0 + h.0 > height || boxes.iter().any(|b| b.bounds.origin.y != top)
            {
                continue;
            }
            let edge = boxes
                .iter()
                .map(|b| b.bounds.origin.x.0 + b.bounds.size.width.0)
                .fold(0f32, f32::max);
            let edge = if shifted && edge <= left {
                let room = right - left;
                let reserve = if room >= 230. { 108. } else { 14. };
                let dirty = *dirty;
                layer = layer.child(
                    view()
                        .test_id("texzi.results.pinnedGroup")
                        .absolute()
                        .top(top)
                        .left(px(left + 4.))
                        .right(px(reserve))
                        .h(h)
                        .justify_center()
                        .overflow_hidden()
                        .child(
                            text(self.text[bytes.clone()].to_owned())
                                .text_size(px(font_size("meta")))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || {
                                    color(if dirty { "warning-fg" } else { "ink-1" })
                                })
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Middle),
                        ),
                );
                right - reserve - 8.
            } else {
                edge
            };
            if right - edge < 110. {
                continue;
            }
            layer = layer.child(
                view()
                    .absolute()
                    .top(top)
                    .left(px(edge + 8.))
                    .right(px(14.))
                    .h(h)
                    .items_end()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        text(crate::i18n::format(
                            "resultsDoc.groupCount",
                            &[("count", &count)],
                        ))
                        .text_color(secondary_foreground)
                        .text_size(px(font_size("meta")))
                        .number_of_lines(1),
                    ),
            );
        }
        layer
    }

    fn step(&self, at: Option<EditorPosition>, previous: bool) -> Option<EditorRange> {
        let key = |p: EditorPosition| (p.line, p.column);
        let found = if previous {
            self.marks
                .iter()
                .rev()
                .find(|d| at.is_some_and(|p| key(d.range.start) < key(p)))
                .or_else(|| self.marks.last())
        } else {
            self.marks
                .iter()
                .find(|d| at.is_some_and(|p| key(d.range.start) > key(p)))
                .or_else(|| self.marks.first())
        };
        found.map(|d| d.range)
    }

    fn target(&self, pos: EditorPosition) -> Option<usize> {
        let row = self.rows.get(&pos.line)?;
        row.iter()
            .find(|(r, _)| r.contains(&pos.column) || r.start == pos.column)
            .or_else(|| row.iter().find(|(r, _)| r.end == pos.column))
            .or_else(|| row.first())
            .map(|(_, i)| *i)
    }
    fn jump(&self, s: &Rc<Shell>, page: &Rc<Page>, pos: EditorPosition) {
        if s.results.active.get() != Some(page.id)
            || !s.results.get(page.id).is_some_and(|p| Rc::ptr_eq(&p, page))
        {
            return;
        }
        let Some(index) = self.target(pos) else {
            return;
        };
        let hit = &page.hits[index];
        let root = page.root.clone().unwrap_or_default();
        let Some(stamp) = hit.stamp.clone() else {
            return;
        };
        if stamp.draft.is_some() {
            open_source_hit(s, hit, root, true);
            return;
        }
        let path = hit.path.clone();
        let page = page.clone();
        let weak = Rc::downgrade(s);
        s.owner.run(|| {
            spawn(async move {
                let verified = blocking(move || {
                    texzi_app::folder_subject::read(&path, &AtomicBool::new(false)).is_ok_and(
                        |file| {
                            let digest: [u8; 32] = Sha256::digest(&file.bytes).into();
                            stamp.disk_id.is_some()
                                && file.identity == stamp.disk_id
                                && stamp.raw_digest == Some(digest)
                        },
                    )
                })
                .await;
                let Some(s) = weak.upgrade() else {
                    return;
                };
                if s.results.active.get() != Some(page.id)
                    || !s
                        .results
                        .get(page.id)
                        .is_some_and(|p| Rc::ptr_eq(&p, &page))
                    || s.modal.get()
                    || s.handoff_pending.get()
                {
                    return;
                }
                if matches!(verified, Ok(true)) {
                    open_source_hit(&s, &page.hits[index], root, true);
                } else {
                    s.notice.set(tr("resultsDoc.stale").into());
                }
            })
        });
    }
}

#[cfg(test)]
pub(in crate::app_shell) fn publish_folder_fixture(s: &Rc<Shell>, root: PathBuf) -> String {
    let drafts = replace::drafts::capture(s, &root);
    let report = scan_documents(
        root.clone(),
        "星轨".into(),
        Flags::default(),
        Arc::new(AtomicBool::new(false)),
        Default::default(),
        None,
        drafts,
    );
    assert_eq!(report.hits.len(), 4);
    assert!(
        report
            .hits
            .iter()
            .all(|h| h.stamp.as_ref().unwrap().draft.is_some())
    );
    s.root.set(Some(root.clone()));
    s.search_rules.set(s.settings.folder_rules(&root));
    s.search_query.set("星轨".into());
    s.search_scope.set(SearchScope::Folder);
    s.search_origin
        .set(Some((root, "星轨".into(), s.search_flags.get())));
    s.hits.set(report.hits);
    s.panel.set("folder".into());
    open(s);
    let page = s.results.get(s.results.active.get().unwrap()).unwrap();
    assert!(!page.description.contains(r"\?"));
    let frozen = page.plain();
    let root = page.root.clone().unwrap();
    let target = root.join("新稿.md");
    let doc = s.docs.with(|docs| {
        docs.iter()
            .find(|d| d.path.get().as_ref() == Some(&target))
            .unwrap()
            .clone()
    });
    assert!(doc.source.is_dirty().unwrap());
    tokio::runtime::Handle::current()
        .block_on(doc.source.save_file(target.clone(), true, false))
        .unwrap();
    assert!(!doc.source.is_dirty().unwrap());
    assert_eq!(s.results.get(page.id).unwrap().plain(), frozen);
    let fresh = scan_documents(
        root.clone(),
        page.query.clone(),
        page.flags,
        Arc::new(AtomicBool::new(false)),
        page.rules.clone(),
        None,
        replace::drafts::capture(s, &root),
    );
    let hit = fresh.hits.iter().find(|h| h.path == target).unwrap();
    let old = page.hits.iter().find(|h| h.path == target).unwrap();
    assert_eq!(
        old.stamp.as_ref().unwrap().draft,
        hit.stamp.as_ref().unwrap().draft
    );
    assert_eq!(page.file(hit), "新稿.md");
    assert!(page.file(old).ends_with(tr("resultsDoc.draft")));
    frozen
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, Size,
        element::{Environment, Root},
        platform::Os,
    };
    fn hits(
        path: &str,
        rope: &Rope,
        ranges: &[Range<usize>],
        draft: Option<(u64, u64)>,
    ) -> Vec<SearchHit> {
        let mut stamp = FileStamp::new(rope);
        stamp.draft = draft;
        stamp.capture_lines(rope, ranges);
        let stamp = Arc::new(stamp);
        ranges
            .iter()
            .map(|r| SearchHit::preview(Path::new(path), rope, r.clone(), Some(stamp.clone())))
            .collect()
    }
    fn page(hits: Vec<SearchHit>) -> Page {
        Page {
            id: 1,
            root: Some("root".into()),
            query: "星".into(),
            flags: Flags::default(),
            rules: Default::default(),
            description: "root".into(),
            summary: "4 matches".into(),
            hits,
            dirty: false,
            local: None,
        }
    }
    #[test]
    fn grouped_unclipped_lines_keep_distinct_utf16_targets_and_byte_receipts() {
        let prefix = "甲🧭".repeat(120);
        let raw = format!("{prefix}星e\u{301}星\n尾");
        let rope = Rope::from_str(&raw);
        let ranges: Vec<_> = raw.match_indices('星').map(|(b, _)| b..b + 3).collect();
        let mut rows = hits("root/a/file.md", &rope, &ranges, Some((7, 4)));
        rows.extend(hits("root/b/file.md", &rope, &ranges, None));
        let p = page(rows);
        let listing = Listing::from_page(&p);
        assert_eq!(listing.marks.len(), 4);
        assert_eq!(
            listing
                .groups
                .iter()
                .map(|(r, n, ..)| (r.start.line, *n))
                .collect::<Vec<_>>(),
            [(0, 2), (2, 2)]
        );
        assert_eq!(
            listing
                .structure
                .iter()
                .filter(|d| d.line_class.is_some())
                .count(),
            2
        );
        let initial = listing.step(None, false).unwrap();
        let last = listing.step(Some(initial.start), true).unwrap();
        assert_eq!(listing.target(last.start), Some(3));
        assert_eq!(listing.step(Some(last.start), false), Some(initial));
        assert_eq!(listing.text.matches(&prefix).count(), 2);
        assert_eq!(p.plain().matches(&prefix).count(), 2);
        assert_eq!(p.collect().len(), 2);
        for (i, (row, col)) in [(1, 363), (1, 366), (3, 363), (3, 366)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(listing.target(EditorPosition::new(row, col)), Some(i));
            assert_eq!(p.hits[i].source_match, ranges[i % 2]);
        }
        assert_eq!(listing.target(EditorPosition::new(2, 0)), None);
    }
    #[cfg(windows)]
    mod mounted {
        use super::*;
        use crate::app_shell::reading_column_tests::{inspect, settle_layout};
        use nsh_core::{EventKind, EventPayload, MountItem};

        thread_local! {
            static BUFFER: Cell<Option<ComponentRef<Editor>>> = const { Cell::new(None) };
        }

        #[component]
        fn LongResultFixture() -> impl IntoElement {
            let s = Shell::new();
            let raw = format!("{}星轨和星轨", "前".repeat(768));
            let ranges = raw
                .match_indices("星轨")
                .map(|(b, v)| b..b + v.len())
                .collect::<Vec<_>>();
            let mut p = page(hits("root/稿.md", &Rope::from_str(&raw), &ranges, None));
            p.description = "D:/fixtures/root · exclude/** · 3000".into();
            p.summary = "2 hits".into();
            p.dirty = true;
            s.results.tabs.set(vec![Rc::new(p)]);
            select(&s, 1);
            BUFFER.set(Some(s.results.reference));
            // Leave room for a 284 DIP search rail in the regular client.
            view()
                .size_full()
                .child(view().w_full().max_w(px(676.)).h_full().child(body(s, 1)))
        }

        #[test]
        fn paper_stays_separate_and_long_line_navigation_preserves_the_snapshot() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _guard = rt.enter();
            for (width, height, dark) in [(960., 640., false), (335., 480., true)] {
                let size = Size::new(px(width), px(height));
                let mut core = Core::new(ApproxTextEngine, size);
                core.set_task_runtime(rt.handle().clone());
                core.set_environment(Environment {
                    os: Os::Windows,
                    window: size,
                    dark,
                    reduce_motion: true,
                    ..Default::default()
                });
                core.set_tokens(nsh_base::tokens_of(None).unwrap());
                core.mount_root(&Root::of::<LongResultFixture>());
                let mut names = BTreeMap::new();
                for (action, column) in [
                    ("texzi.results.next", 771),
                    ("texzi.results.next", 774),
                    ("texzi.results.previous", 771),
                    ("texzi.results.wrap", 771),
                    ("texzi.results.details", 771),
                ] {
                    settle_layout(&mut core, |item| {
                        if let MountItem::ViewProps { id, props } = item
                            && let Some(name) = props.test_id
                        {
                            names.insert(name.to_string(), id);
                        }
                    });
                    if action == "texzi.results.next" && column == 771 {
                        for x in [4096., 0.] {
                            inspect(&mut core, move || {
                                let api = BUFFER.get().unwrap().api::<EditorApi>().unwrap();
                                api.set_scroll_offset(point(px(x), px(0.)));
                            });
                            let mut pinned = Vec::new();
                            settle_layout(&mut core, |item| {
                                if let MountItem::ViewProps { id, props } = item
                                    && let Some(name) = props.test_id
                                    && name.starts_with("texzi.results.pinned")
                                {
                                    pinned.push((name.to_string(), id));
                                }
                            });
                            let span = inspect(&mut core, || {
                                BUFFER
                                    .get()
                                    .unwrap()
                                    .api::<EditorApi>()
                                    .unwrap()
                                    .text_viewport_span()
                            });
                            eprintln!("width={width} x={x} span={span:?} pinned={pinned:?}");
                            if x > 0. {
                                for name in
                                    ["texzi.results.pinnedGroup", "texzi.results.pinnedNumber"]
                                {
                                    let id = pinned.iter().find(|(n, _)| n == name).unwrap().1;
                                    let rect = core.measure(id).unwrap();
                                    assert!(
                                        rect.frame.size.width.0 > 10.
                                            && rect.page.x.0 >= 0.
                                            && rect.page.x.0 + rect.frame.size.width.0 <= width
                                    );
                                }
                            } else {
                                assert!(pinned.is_empty());
                            }
                        }
                    }
                    let controls = core.measure(names["texzi.results.controls"]).unwrap();
                    let paper = core.measure(names["texzi.results.paper"]).unwrap();
                    assert!(
                        controls.frame.size.height.0 > 0.
                            && controls.page.y.0 + controls.frame.size.height.0 < paper.page.y.0
                    );
                    assert!(
                        paper.frame.size.height.0 > 100.
                            && paper.page.y.0 + paper.frame.size.height.0 <= height
                    );
                    assert!(!names.contains_key("texzi.results.description"));
                    assert!(core.component_event(
                        names[action],
                        EventKind::Press,
                        &EventPayload::None
                    ));
                    let mut expanded = false;
                    settle_layout(&mut core, |item| {
                        if let MountItem::ViewProps { props, .. } = item
                            && props.test_id.as_deref() == Some("texzi.results.description")
                        {
                            expanded = true;
                        }
                    });
                    assert_eq!(expanded, action == "texzi.results.details");
                    inspect(&mut core, move || {
                        let api = BUFFER.get().unwrap().api::<EditorApi>().unwrap();
                        assert_eq!(api.selections()[0].head, EditorPosition::new(1, column));
                        assert_eq!(api.selected_text(), "星轨");
                        assert_eq!(
                            api.value().lines().nth(1).unwrap(),
                            format!("1  {}星轨和星轨", "前".repeat(768))
                        );
                    });
                }
            }
        }
    }

    #[component]
    fn ResultFixture() -> impl IntoElement {
        let s = Shell::new();
        let doc = s.add_with_mode(NativeView::fixture("甲星乙星"), None, Some(false));
        let snap = doc.source.search_snapshot().unwrap().0;
        let p = Rc::new(page(hits(
            "稿.md",
            snap.body.source(),
            &[3..6, 9..12],
            Some((doc.id, snap.revision.0)),
        )));
        s.results.tabs.set(vec![p.clone()]);
        select(&s, 1);
        s.panel.set("folder".into());
        s.search_query.set("下一场".into());
        s.close_panel();
        assert!(s.current().is_none());
        let listing = Listing::from_page(&p);
        listing.jump(&s, &p, EditorPosition::new(1, 6));
        assert_eq!(s.current().unwrap().id, doc.id);
        assert_eq!(
            doc.source.snapshot().unwrap().selections.ranges,
            vec![(9, 12)]
        );
        let copy = collect::independent(&s, &p.plain()).unwrap();
        s.add_with_mode(copy.clone(), None, Some(false));
        assert!(copy.is_dirty().unwrap());
        assert_eq!(
            doc.source
                .search_snapshot()
                .unwrap()
                .0
                .body
                .source()
                .to_string(),
            "甲星乙星"
        );
        select(&s, 1);
        let reference = s.results.reference;
        let check = s.clone();
        let original = doc.id;
        view()
            .size_full()
            .child(with_editor(s, 1, reference))
            .child(
                nsh_base::button()
                    .accessibility_label("select result")
                    .on_press(move |_: &()| {
                        let api = reference.api::<EditorApi>().unwrap();
                        api.set_selections(vec![nsh_base::editor::EditorSelection::new(
                            EditorPosition::new(1, 5),
                            EditorPosition::new(1, 6),
                        )]);
                        assert_eq!(api.selected_text(), "乙");
                    }),
            )
            .child(
                nsh_base::button()
                    .accessibility_label("check result")
                    .on_press(move |_: &()| {
                        assert_eq!(check.current().unwrap().id, original);
                        assert_eq!(
                            doc.source.snapshot().unwrap().selections.ranges,
                            vec![(9, 12)]
                        );
                    }),
            )
    }
    #[test]
    fn snapshot_survives_search_and_opens_the_second_hit_without_modifying_the_original() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = rt.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(px(335.), px(480.)));
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<ResultFixture>(|| ()));
        use nsh_core::{
            EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, ViewKind, keymap::Keystroke,
        };
        let mut input = None;
        let mut controls = BTreeMap::new();
        let mut keys = None;
        for step in 0..4 {
            for _ in 0..4 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::Create {
                                id,
                                kind: ViewKind::Input,
                            } => input = Some(id),
                            MountItem::ViewProps { id, props } => {
                                if let Some(label) = props.accessibility.label {
                                    controls.insert(label.to_string(), id);
                                }
                            }
                            MountItem::AccessibilityLabel {
                                id,
                                label: Some(label),
                            } => {
                                controls.insert(label.to_string(), id);
                            }
                            MountItem::Keymap(map) => keys = Some(map),
                            _ => {}
                        }
                    }
                }
            }
            match step {
                0 => {
                    let id = input.unwrap();
                    core.set_states(id, nsh_core::tailwind::state::FOCUSED);
                    assert!(core.component_event(id, EventKind::Focus, &EventPayload::None));
                }
                1 => assert!(core.component_event(
                    controls["select result"],
                    EventKind::Press,
                    &EventPayload::None
                )),
                2 => {
                    let id = keys
                        .as_ref()
                        .unwrap()
                        .find(Keystroke::parse_with("enter", false).unwrap(), true, false)
                        .fired()
                        .unwrap();
                    assert!(core.component_event(
                        ROOT_ID,
                        EventKind::KeyCommand,
                        &EventPayload::Value(PayloadValue::Number(id as f64))
                    ));
                }
                _ => assert!(core.component_event(
                    controls["check result"],
                    EventKind::Press,
                    &EventPayload::None
                )),
            }
        }
    }
}
