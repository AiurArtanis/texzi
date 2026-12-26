//! A diagram is a sibling of the live code editing slot. The only way
//! back into the Store is the normal revision-checked source selection.
use super::*;
use nsh_base::rich_editor::view::NodeViewCx;
use texzi_markdown::mermaid::{Diagnostic, Request};

// NSH can replace a CodeCard when a preceding text edit changes its
// coordinates. Retain only verified pictures within this editor mount, so a
// remount can bind the same ImageSrc in its first commit. No cross-note keys.
#[derive(Default)]
struct Completed {
    entries: std::collections::VecDeque<(bool, Rc<str>, Picture)>,
}
impl Completed {
    fn find(&self, dark: bool, fence: &str) -> Option<Picture> {
        self.entries
            .iter()
            .find(|(theme, bytes, _)| *theme == dark && bytes.as_ref() == fence)
            .map(|(_, _, picture)| picture.clone())
    }
    fn keep(&mut self, dark: bool, bytes: Rc<str>, picture: Picture) {
        self.entries
            .retain(|(theme, fence, _)| *theme != dark || *fence != bytes);
        self.entries.push_front((dark, bytes, picture));
        while self.entries.len() > 24
            || self.entries.iter().map(|(_, _, p)| p.bytes).sum::<usize>() > 40 << 20
        {
            self.entries.pop_back();
        }
    }
}

#[derive(Clone)]
struct Context {
    completed: Rc<RefCell<Completed>>,
    shell: Weak<Shell>,
    doc: Weak<Document>,
    second: bool,
}
pub(in crate::app_shell) fn provide(shell: &Rc<Shell>, doc: &Rc<Document>, second: bool) {
    provide_context(Context {
        completed: Default::default(),
        shell: Rc::downgrade(shell),
        doc: Rc::downgrade(doc),
        second,
    });
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    revision: u64,
    range: Range<usize>,
    dark: bool,
}
impl Context {
    fn enabled(&self) -> Option<(u64, bool)> {
        let shell = self.shell.upgrade()?;
        let doc = self.doc.upgrade()?;
        if !doc.gate.rich_mode.get() || shell.preference(settings::MERMAID_PREVIEW) == false {
            return None;
        }
        Some((
            doc.gate.selection_view().body_snapshot()?.revision.0,
            dark(),
        ))
    }
    fn key(&self, pos: usize) -> Option<Key> {
        let (revision, dark) = self.enabled()?;
        self.doc
            .upgrade()?
            .gate
            .with_visible_projection(revision, |p| {
                let at = p.doc.resolve(pos).ok()?;
                let b = p.blocks.get(at.index(0))?;
                if at.depth != 0 || b.opaque || b.node.ty().name() != "codeBlock" {
                    return None;
                }
                Some(Key {
                    revision,
                    range: b.source.clone(),
                    dark,
                })
            })?
    }
    fn with_source<T>(&self, key: &Key, read: impl FnOnce(&str) -> T) -> Option<T> {
        let doc = self.doc.upgrade()?;
        doc.gate
            .with_visible_projection(key.revision, |p| p.source.get(key.range.clone()).map(read))?
    }
    fn source(&self, key: &Key) {
        if let (Some(s), Some(d)) = (self.shell.upgrade(), self.doc.upgrade()) {
            if let Err(error) = d.gate.edit_mermaid_block(key.revision, key.range.clone()) {
                d.gate.status.set(error)
            } else {
                s.focus_group(if self.second { 2 } else { 1 })
            }
        }
    }
}
fn diagnostic(err: Diagnostic) -> &'static str {
    match err {
        Diagnostic::Unsupported => "viewer.unsupported",
        Diagnostic::Unclosed => "viewer.unclosed",
        Diagnostic::TooLarge => "viewer.limit",
        Diagnostic::Unsafe => "viewer.unsafe",
        Diagnostic::Busy => "viewer.busy",
        Diagnostic::Invalid | Diagnostic::NotMermaid => "viewer.invalid",
    }
}

pub(crate) fn inline(cx: &NodeViewCx) -> Option<AnyElement> {
    let context = use_context::<Context>()?;
    let get = cx.get_pos();
    let node = cx.node();
    let version = computed({
        let c = context.clone();
        move || {
            let n = node.get();
            let lang = n.attrs().get("language")?.as_str()?;
            if !lang
                .split_ascii_whitespace()
                .next()?
                .eq_ignore_ascii_case("mermaid")
            {
                return None;
            }
            c.enabled()
        }
    });
    // Store and projection publish before NSH updates the position tree.
    // get_pos isn't reactive by itself. Read it only after this render's
    // reconciliations and publish into the same batch, before presentation.
    let key = signal(None);
    {
        let context = context.clone();
        let pos = get.clone();
        effect(move || {
            let target = version.get();
            let c = context.clone();
            let pos = pos.clone();
            nsh_core::element::after_render(move || {
                if key.try_get().is_none() {
                    return;
                }
                let next = target.and_then(|v| {
                    let k = c.key(pos()?)?;
                    ((k.revision, k.dark) == v).then_some(k)
                });
                let _ = key.try_set(next);
            });
        });
    }
    // Keep a completed surface (including pan and zoom) when an edit only
    // changes its coordinates. Equality compares all authored fence bytes,
    // never a hash. The current revision and position remain independently
    // authoritative for pending work and the edit-source action.
    let appearance = computed({
        let c = context.clone();
        move || {
            let k = key.get()?;
            untracked(|| {
                c.with_source(&k, |bytes| {
                    let fence = (bytes.len() <= texzi_markdown::mermaid::MAX_FENCE_BYTES)
                        .then(|| Rc::<str>::from(bytes));
                    (k.dark, fence)
                })
            })
        }
    });
    Some(
        dynamic(move || {
            let (theme, bytes) = appearance.get()?;
            let existing = bytes
                .as_deref()
                .and_then(|fence| context.completed.borrow().find(theme, fence));
            let data = signal_with(existing.map(Ok), SignalEquals::Never);
            let task = context.clone();
            let pos = get.clone();
            effect(move || {
                if data.with(Option::is_some) {
                    return;
                }
                let Some(current) = key.get() else { return };
                let task = task.clone();
                let bytes = bytes.clone();
                let pos = pos.clone();
                spawn(async move {
                    timer(Duration::from_millis(160)).await;
                    let live = || pos().and_then(|p| task.key(p)).as_ref() == Some(&current);
                    if !live() {
                        return;
                    }
                    // Limit waiters independently of the CPU permit. One visible
                    // card holds at most one bounded fence. Unmount drops its task.
                    static QUEUE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);
                    static READY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
                    let Ok(_admission) = QUEUE.try_acquire() else {
                        data.set(Some(Err("viewer.busy")));
                        return;
                    };
                    let Ok(_ready) = READY.acquire().await else {
                        return;
                    };
                    if !live() {
                        return;
                    }
                    let Some(request) = task.with_source(&current, |bytes| {
                        Request::new(bytes, current.range.start, current.revision, current.dark)
                    }) else {
                        return;
                    };
                    let req = match request {
                        Ok(r) => r,
                        Err(e) => {
                            data.set(Some(Err(diagnostic(e))));
                            return;
                        }
                    };
                    let worker = req.clone();
                    let result = decode::serial(move || {
                        let diagram = worker.render().map_err(diagnostic)?;
                        decode::svg(&diagram.svg, 1280)
                    })
                    .await;
                    if live()
                        && task.with_source(&current, |bytes| {
                            req.matches(bytes, current.range.start, current.revision, current.dark)
                        }) == Some(true)
                    {
                        if let (Some(fence), Ok(pic)) = (bytes, &result) {
                            task.completed
                                .borrow_mut()
                                .keep(current.dark, fence, pic.clone());
                        }
                        data.set(Some(result));
                    }
                });
            });
            let source = context.clone();
            let shell = context.shell.clone();
            let fullscreen = Rc::new(Cell::new(None));
            let opened = fullscreen.clone();
            let closing = shell.clone();
            cleanup(move || {
                if let Some(s) = closing.upgrade()
                    && let Some(id) = opened.get()
                    && s.viewer.full.get_untracked().is_some_and(|f| f.id == id)
                {
                    s.viewer.leave(&s);
                }
            });
            Some(
                view()
                    .test_id("texzi.mermaid")
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(text("Mermaid").text_color(|| color("ink-2")))
                            .child(button(tr("viewer.source"), move || {
                                if let Some(current) = key.get_untracked() {
                                    source.source(&current)
                                }
                            })),
                    )
                    .child(dynamic(move || match data.get() {
                        Some(Ok(pic)) => {
                            let snap = pic.clone();
                            let show = shell.clone();
                            let id = fullscreen.clone();
                            view().h(px(320.)).child(canvas(
                                pic,
                                move || {
                                    if let Some(s) = show.upgrade() {
                                        id.set(Some(expand(&s, snap.clone())));
                                    }
                                },
                                super::surface::Canvas::Embedded,
                            ))
                        }
                        Some(Err("viewer.busy")) => view()
                            .p(px(8.))
                            .gap(px(4.))
                            .child(text(tr("viewer.busy")).text_color(|| color("muted-readable")))
                            .child(button(tr("viewer.reload"), move || data.set(None))),
                        other => view().p(px(8.)).child(
                            text(tr(other.and_then(Result::err).unwrap_or("viewer.loading")))
                                .text_color(|| color("muted-readable")),
                        ),
                    })),
            )
        })
        .into_element(),
    )
}
