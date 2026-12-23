use super::*;
use crate::i18n::text as tr;
use nsh_core::element::{ClipboardWrite, scroll, set_clipboard};

pub(in crate::app_shell) struct State {
    pub(in crate::app_shell) active: Signal<Option<u64>>,
    tabs: Signal<Vec<Rc<Page>>>,
    next: Cell<u64>,
}
impl State {
    pub(in crate::app_shell) fn new() -> Self {
        Self {
            active: signal(None),
            tabs: signal(vec![]),
            next: Cell::new(1),
        }
    }
    pub(in crate::app_shell) fn ids(&self) -> Vec<u64> {
        self.tabs.with(|tabs| tabs.iter().map(|p| p.id).collect())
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
    hits: Vec<SearchHit>,
    dirty: bool,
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
        let draft = self.dirty
            || self.root.is_some() && h.stamp.as_ref().is_some_and(|st| st.draft.is_some());
        if draft {
            format!("{} · {}", name.display(), tr("resultsDoc.draft"))
        } else {
            name.display().to_string()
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
fn describe(
    root: &Path,
    flags: Flags,
    rules: &crate::quick_open::FolderRules,
    n: &SearchStatus,
) -> String {
    format!(
        "{} · {} · {} {} · {} {} {} {}",
        root.display(),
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
            root: Some(root),
            query,
            flags,
            rules,
            hits: s.hits.get(),
            dirty: false,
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
pub(in crate::app_shell) fn open(s: &Rc<Shell>) {
    let id = s.results.next.get();
    let Some(page) = capture(s, id) else {
        s.notice.set(tr("resultsDoc.empty").into());
        return;
    };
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
        // A local result belongs to the exact active file, projection and selection scope.
        let new = capture(s, old.id).filter(|p| {
            p.root.is_none()
                && p.flags == old.flags
                && p.query == old.query
                && p.hits[0].stamp.as_ref().unwrap().draft.map(|v| v.0)
                    == old.hits[0].stamp.as_ref().unwrap().draft.map(|v| v.0)
        });
        if let Some(page) = new {
            replace_page(s, old, page);
        } else {
            s.notice.set(tr("resultsDoc.stale").into());
        }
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
            let description = describe(&root, flags, &old.rules, &r.status());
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
                    dirty: false,
                },
            );
        })
    });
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
    let tab = view().flex_row().items_center().h(px(32.));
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
                .accessibility_label(title.clone())
                .child(shell_glyph("search-to-doc", 15.))
                .child(text(title).truncate())
                .on_press(move |_: &()| select(&open, id)),
        )
        .child(
            icon_button("close", tr("resultsDoc.close"), 24., 13.)
                .on_press(move |_: &()| close(&s, id)),
        )
}
pub(in crate::app_shell) fn body(s: Rc<Shell>, id: u64) -> View {
    let mut content = view()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .p(px(12.))
        .gap(px(6.));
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
    content = content
        .child(text(page.title()))
        .child(text(page.description.clone()))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    nsh_base::button()
                        .child(text(tr("resultsDoc.refresh")))
                        .on_press(move |_: &()| refresh(&refresh_s, &refresh_p)),
                )
                .child(
                    nsh_base::button()
                        .child(text(tr("resultsDoc.copy")))
                        .on_press(move |_: &()| copy(&copy_s, copy_p.plain())),
                )
                .child(
                    nsh_base::button()
                        .child(text(tr("resultsDoc.edit")))
                        .on_press(move |_: &()| {
                            match collect::independent(&edit, &editable.plain()) {
                                Ok(source) => {
                                    edit.add_with_mode(source, None, Some(false));
                                }
                                Err(e) => edit.notice.set(e),
                            }
                        }),
                )
                .child(
                    icon_button("blitz-collect", tr("command.texzi.blitz.collect"), 28., 16.)
                        .on_press(move |_: &()| collect::results(&gather, collected.collect())),
                ),
        );
    let mut rows = view().gap(px(4.));
    let mut last = None;
    for hit in page.rows() {
        if last != Some(&hit.path) {
            rows = rows.child(text(page.file(hit)));
            last = Some(&hit.path);
        }
        let Some((_, value)) = line(hit) else {
            continue;
        };
        let body = value.clone();
        let title = format!("{}  {}", hit.line, body);
        let back = s.clone();
        let ctrl = s.clone();
        let root = page.root.clone().unwrap_or_default();
        let h = hit.clone();
        rows = rows.child(
            view()
                .flex_row()
                .items_center()
                .child(
                    nsh_base::button()
                        .flex_1()
                        .min_w(px(0.))
                        .accessibility_label(title.clone())
                        .child(text(title))
                        .on_press(move |_: &()| open_source_hit(&back, &h, root.clone(), true)),
                )
                .child(
                    icon_button("copy", tr("resultsDoc.row"), 26., 14.)
                        .on_press(move |_: &()| copy(&ctrl, body.to_string())),
                ),
        );
    }
    content.child(scroll().flex_1().min_h(px(0.)).child(rows))
}
