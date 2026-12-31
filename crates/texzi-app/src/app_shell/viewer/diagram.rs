//! A diagram is a sibling of the live code editing slot. The only way
//! back into the Store is the normal revision-checked source selection.
use super::*;
use nsh_base::rich_editor::view::NodeViewCx;
use texzi_markdown::mermaid::{Diagnostic, DiagramTheme, Request};

// NSH can replace a CodeCard when a preceding text edit changes its
// coordinates. Retain only verified pictures within this editor mount, so a
// remount can bind the same ImageSrc in its first commit. No cross-note keys.
#[derive(Default)]
struct Completed {
    entries: std::collections::VecDeque<(DiagramTheme, Rc<str>, Picture)>,
    seen: std::collections::VecDeque<Seen>,
}

/// A diagram as its card showed it last: the bytes in front of it and behind
/// it, its text, and the last picture that could be drawn.
struct Seen {
    before: usize,
    behind: usize,
    fence: Rc<str>,
    picture: Option<Picture>,
}
impl Completed {
    /// The last picture of the diagram that is here now. An edit changes its
    /// text, or what is on one side of it, so that one of the three stays.
    fn recall(&self, key: &Key, fence: &str) -> Option<Picture> {
        let text = |seen: &&Seen| seen.fence.as_ref() == fence;
        let place = |seen: &&Seen| seen.before == key.range.start || seen.behind == key.behind;
        let seen = self.seen.iter();
        seen.clone()
            .find(text)
            .or_else(|| seen.clone().find(place))?
            .picture
            .clone()
    }
    fn remember(&mut self, key: &Key, fence: Rc<str>, picture: Option<Picture>) {
        let (before, behind) = (key.range.start, key.behind);
        self.seen
            .retain(|seen| seen.before != before && seen.behind != behind);
        self.seen.push_front(Seen {
            before,
            behind,
            fence,
            picture,
        });
        self.seen.truncate(24);
    }
    fn find(&self, theme: DiagramTheme, fence: &str) -> Option<Picture> {
        self.entries
            .iter()
            .find(|(stored, bytes, _)| *stored == theme && bytes.as_ref() == fence)
            .map(|(_, _, picture)| picture.clone())
    }
    fn keep(&mut self, theme: DiagramTheme, bytes: Rc<str>, picture: Picture) {
        self.entries
            .retain(|(stored, fence, _)| *stored != theme || *fence != bytes);
        self.entries.push_front((theme, bytes, picture));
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
    visuals: Option<crate::origami::VisualPreferences>,
    shell: Weak<Shell>,
    doc: Weak<Document>,
    second: bool,
}
pub(in crate::app_shell) fn provide(shell: &Rc<Shell>, doc: &Rc<Document>, second: bool) {
    provide_context(Context {
        completed: Default::default(),
        visuals: use_context(),
        shell: Rc::downgrade(shell),
        doc: Rc::downgrade(doc),
        second,
    });
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    revision: u64,
    range: Range<usize>,
    /// How much of the document follows.
    behind: usize,
    theme: DiagramTheme,
}
impl Context {
    fn enabled(&self) -> Option<(u64, DiagramTheme)> {
        let shell = self.shell.upgrade()?;
        let doc = self.doc.upgrade()?;
        if !doc.gate.rich_mode.get() || shell.preference(settings::MERMAID_PREVIEW) == false {
            return None;
        }
        Some((
            doc.gate.selection_view().body_snapshot()?.revision.0,
            match self.visuals.and_then(|v| v.contrast_colors()) {
                Some((canvas, text, highlight)) => {
                    DiagramTheme::high_contrast(canvas, text, highlight)
                }
                None => DiagramTheme::palette(shell.settings.palette().key(), dark()),
            },
        ))
    }
    fn key(&self, pos: usize) -> Option<Key> {
        let (revision, theme) = self.enabled()?;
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
                    behind: p.source.len() - b.source.end,
                    theme,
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
                    ((k.revision, k.theme) == v).then_some(k)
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
                    (k.theme, fence)
                })
            })
        }
    });
    // The picture of the last text that could be drawn. It stays while the
    // author is still writing, and next to the reason when the text is wrong.
    // The next card for the same diagram finds it as well.
    let kept = Rc::new(RefCell::new(None::<Picture>));
    let remember = {
        let (context, kept) = (context.clone(), kept.clone());
        move |key: &Key, fence: Rc<str>| {
            let mut completed = context.completed.borrow_mut();
            let mut kept = kept.borrow_mut();
            if kept.is_none() {
                *kept = completed.recall(key, &fence);
            }
            completed.remember(key, fence, kept.clone());
        }
    };
    {
        let remember = remember.clone();
        effect(move || {
            let Some(key) = key.get() else { return };
            if let Some((_, Some(fence))) = appearance.get_untracked() {
                remember(&key, fence);
            }
        });
    }
    Some(
        dynamic(move || {
            let (theme, bytes) = appearance.get()?;
            let existing = bytes
                .as_deref()
                .and_then(|fence| context.completed.borrow().find(theme, fence));
            if let Some(picture) = &existing {
                kept.replace(Some(picture.clone()));
            }
            if let (Some(key), Some(fence)) = (key.get_untracked(), &bytes) {
                remember(&key, fence.clone());
            }
            let data = signal_with(existing.map(Ok), SignalEquals::Never);
            let drawn = kept.clone();
            let remember = remember.clone();
            let name = signal(None::<&'static str>);
            let task = context.clone();
            let pos = get.clone();
            effect(move || {
                if data.with(Option::is_some) {
                    return;
                }
                let Some(current) = key.get() else { return };
                let task = task.clone();
                let drawn = drawn.clone();
                let remember = remember.clone();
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
                        Request::new(bytes, current.range.start, current.revision, current.theme)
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
                            req.matches(bytes, current.range.start, current.revision, current.theme)
                        }) == Some(true)
                    {
                        if matches!(result, Err("viewer.unsupported")) {
                            name.set(req.diagram_name());
                        }
                        if let Ok(picture) = &result {
                            drawn.replace(Some(picture.clone()));
                        }
                        if let (Some(fence), Ok(pic)) = (bytes, &result) {
                            remember(&current, fence.clone());
                            task.completed
                                .borrow_mut()
                                .keep(current.theme, fence, pic.clone());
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
            let kept = kept.clone();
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
                            .child(super::surface::source_button(move || {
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
                            canvas(
                                pic,
                                move || {
                                    if let Some(s) = show.upgrade() {
                                        id.set(Some(expand(&s, snap.clone())));
                                    }
                                },
                                super::surface::Canvas::Embedded,
                            )
                        }
                        state => {
                            let code = state.and_then(Result::err).unwrap_or("viewer.loading");
                            // A diagram of another kind has nothing in common
                            // with the picture.
                            let last = kept.borrow().clone();
                            let last = last.filter(|_| code != "viewer.unsupported").map(|pic| {
                                view()
                                    .test_id("texzi.mermaid.kept")
                                    .pointer_events(PointerEvents::None)
                                    .opacity(if code == "viewer.loading" { 1.0 } else { 0.55 })
                                    .child(canvas(pic, || {}, super::surface::Canvas::Embedded))
                            });
                            if code == "viewer.loading"
                                && let Some(last) = last
                            {
                                return last;
                            }
                            let (icon, tone) = match code {
                                "viewer.loading" => ("info-help", "muted-readable"),
                                "viewer.unsupported" => ("info-help", "iris"),
                                "viewer.busy" | "viewer.unclosed" => {
                                    ("warning-draft", "warning-fg")
                                }
                                "viewer.unsafe" => ("lock-readonly", "error-fg"),
                                _ => ("error-octagon", "error-fg"),
                            };
                            let message = match (code, name.get()) {
                                ("viewer.unsupported", Some(kind)) => crate::i18n::format(
                                    "viewer.unsupportedType",
                                    &[("kind", &kind)],
                                ),
                                ("viewer.limit", _) => tr("viewer.diagramLimit").to_owned(),
                                _ => tr(code).to_owned(),
                            };
                            let message = match &last {
                                Some(_) => format!("{message} {}", tr("viewer.keptPicture")),
                                None => message,
                            };
                            let status =
                                view()
                                    .test_id("texzi.mermaid.status")
                                    .p(px(10.))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        view()
                                            .text_color(move || color(tone))
                                            .child(crate::origami_icons::glyph(icon, 15.)),
                                    )
                                    .child(
                                        text(message)
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_color(|| color("ink-1")),
                                    )
                                    .child((code == "viewer.busy").then(|| {
                                        button(tr("viewer.retry"), move || data.set(None))
                                    }));
                            view().w_full().child(status).child(last)
                        }
                    })),
            )
        })
        .into_element(),
    )
}

#[cfg(test)]
#[test]
fn completed_pictures_are_scoped_to_the_full_theme_and_exact_fence() {
    let mut cache = Completed::default();
    let fence = "~~~mermaid\npie\n \"A\" : 2\n~~~";
    let normal = DiagramTheme::palette("soft-ribbon", false);
    let hc = DiagramTheme::high_contrast(0, 0xffffff, 0xffff00);
    let diagram = Request::new(fence, 0, 1, normal).unwrap().render().unwrap();
    let picture = decode::svg(&diagram.svg, 128).unwrap();
    cache.keep(normal, fence.into(), picture.clone());
    assert!(cache.find(normal, fence).is_some());
    assert!(cache.find(normal, &fence.replace("2", "3")).is_none());
    assert!(
        cache
            .find(DiagramTheme::palette("soft-ribbon", true), fence)
            .is_none()
    );
    assert!(
        cache
            .find(DiagramTheme::palette("mist-white", false), fence)
            .is_none()
    );
    assert!(cache.find(hc, fence).is_none());
    cache.keep(hc, fence.into(), picture);
    assert!(
        cache
            .find(DiagramTheme::high_contrast(0, 0xffffff, 0x00ffff), fence)
            .is_none()
    );
    assert!(cache.find(normal, fence).is_some());
}

#[cfg(test)]
#[test]
fn the_last_picture_follows_its_diagram_through_edits_on_any_side() {
    let theme = DiagramTheme::palette("soft-ribbon", false);
    let fence = "~~~mermaid\npie\n \"A\" : 2\n~~~";
    let diagram = Request::new(fence, 0, 1, theme).unwrap().render().unwrap();
    let picture = decode::svg(&diagram.svg, 128).unwrap();
    let key = |before: usize, text: &str, behind: usize| Key {
        revision: 1,
        range: before..before + text.len(),
        behind,
        theme,
    };
    let mut cache = Completed::default();
    let other = "~~~mermaid\nother";
    cache.remember(&key(10, fence, 50), fence.into(), Some(picture));
    cache.remember(&key(40, other, 20), other.into(), None);
    // Its own text, text above it and text below it.
    let wrong = "~~~mermaid\npie\n \"A\" :\n~~~";
    assert!(cache.recall(&key(10, wrong, 50), wrong).is_some());
    cache.remember(
        &key(10, wrong, 50),
        wrong.into(),
        cache.recall(&key(10, wrong, 50), wrong),
    );
    assert!(cache.recall(&key(15, wrong, 50), wrong).is_some());
    assert!(cache.recall(&key(10, wrong, 53), wrong).is_some());
    // The next diagram moves up when the first one goes, without its picture.
    assert!(cache.recall(&key(10, other, 20), other).is_none());
    assert!(cache.recall(&key(90, "new", 7), "new").is_none());
}
