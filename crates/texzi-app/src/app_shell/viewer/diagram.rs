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
    /// Every picture that is kept, once. They all count for the budget.
    entries: std::collections::VecDeque<(DiagramTheme, Rc<str>, Picture)>,
    /// The text that was drawn last for a block. It names an entry, and is no
    /// picture of its own.
    last: std::collections::VecDeque<(u64, Rc<str>)>,
}
impl Completed {
    /// The last picture of this very block, as long as it has these colours and
    /// shows the same kind of diagram. In doubt there is none.
    fn recall(&self, block: u64, theme: DiagramTheme, fence: &str) -> Option<Picture> {
        let (_, drawn) = self.last.iter().find(|(id, _)| *id == block)?;
        let same = kind(drawn).is_some() && kind(drawn) == kind(fence);
        same.then(|| self.find(theme, drawn)).flatten()
    }
    /// The block shows the picture of this text now.
    fn shows(&mut self, block: u64, fence: Rc<str>) {
        self.last.retain(|(id, _)| *id != block);
        self.last.push_front((block, fence));
        self.last.truncate(24);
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

/// The word that says what a fence draws, such as `flowchart`.
fn kind(fence: &str) -> Option<&str> {
    let mut lines = fence.lines().skip(1).map(str::trim);
    let first = lines.find(|line| !line.is_empty() && !line.starts_with("%%"))?;
    first.split([' ', '\t', ';', ':']).next()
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
    /// The same number for the block through all edits around and inside of it.
    block: u64,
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
                    block: p.identity(&b.source),
                    theme,
                })
            })?
    }
    fn with_source<T>(&self, key: &Key, read: impl FnOnce(&str) -> T) -> Option<T> {
        let doc = self.doc.upgrade()?;
        doc.gate
            .with_visible_projection(key.revision, |p| p.source.get(key.range.clone()).map(read))?
    }
    /// The first press on the picture, and the first step to the source.
    fn select(&self, key: &Key) {
        self.act(|gate| gate.select_diagram(key.revision, key.range.clone()));
    }
    /// The second press on the picture, or its button.
    fn source(&self, key: &Key) {
        self.act(|gate| gate.edit_mermaid_block(key.revision, key.range.clone()));
    }
    fn act(&self, run: impl FnOnce(&crate::rich_owner::ModeGate) -> Result<(), String>) {
        if let (Some(s), Some(d)) = (self.shell.upgrade(), self.doc.upgrade()) {
            match run(&d.gate) {
                Err(error) => d.gate.status.set(error),
                Ok(()) => s.focus_group(if self.second { 2 } else { 1 }),
            }
        }
    }
    /// The picture in the text, for whatever block `key` stands for by then.
    fn object(&self, key: Signal<Option<Key>>) -> super::surface::Canvas {
        let on = |act: fn(&Self, &Key)| {
            let context = self.clone();
            Box::new(move || {
                if let Some(key) = key.get_untracked() {
                    act(&context, &key);
                }
            })
        };
        super::surface::Canvas::Embedded(super::surface::Object {
            select: on(Self::select),
            open: on(Self::source),
        })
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
                    (k.block, k.theme, fence)
                })
            })
        }
    });
    Some(
        dynamic(move || {
            let (block, theme, bytes) = appearance.get()?;
            // The picture of the last text that could be drawn. It stays while
            // the author is still writing, and beside the reason when the text
            // is wrong. A new card for the same block finds it as well.
            let (existing, last) = {
                let mut completed = context.completed.borrow_mut();
                let fence = bytes.as_ref();
                let existing = fence.and_then(|fence| completed.find(theme, fence));
                if let (Some(_), Some(fence)) = (&existing, fence) {
                    completed.shows(block, fence.clone());
                }
                let last = fence.and_then(|fence| completed.recall(block, theme, fence));
                (existing, last)
            };
            let data = signal_with(existing.map(Ok), SignalEquals::Never);
            let name = signal(None::<&'static str>);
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
                        if let (Some(fence), Ok(pic)) = (bytes, &result) {
                            let mut completed = task.completed.borrow_mut();
                            completed.keep(current.theme, fence.clone(), pic.clone());
                            completed.shows(current.block, fence);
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
            let picture = context.clone();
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
                                picture.object(key),
                            )
                        }
                        state => {
                            let code = state.and_then(Result::err).unwrap_or("viewer.loading");
                            // A diagram of another kind has nothing in common
                            // with the picture.
                            let last = last.clone().filter(|_| code != "viewer.unsupported");
                            let last = last.map(|pic| {
                                view()
                                    .test_id("texzi.mermaid.kept")
                                    .pointer_events(PointerEvents::None)
                                    .opacity(if code == "viewer.loading" { 1.0 } else { 0.55 })
                                    .child(canvas(pic, || {}, picture.object(key)))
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
fn the_last_picture_belongs_to_one_block_its_colours_and_its_kind() {
    let (light, dark) = (
        DiagramTheme::palette("soft-ribbon", false),
        DiagramTheme::palette("soft-ribbon", true),
    );
    let fence = "~~~mermaid\npie\n \"A\" : 2\n~~~";
    let diagram = Request::new(fence, 0, 1, light).unwrap().render().unwrap();
    let picture = decode::svg(&diagram.svg, 128).unwrap();
    let mut cache = Completed::default();
    cache.keep(light, fence.into(), picture.clone());
    cache.shows(1, fence.into());
    let wrong = "~~~mermaid\npie\n \"A\" :\n~~~";
    assert!(cache.recall(1, light, wrong).is_some());
    // C11. Another block at the same place, other colours, another kind.
    assert!(cache.recall(2, light, wrong).is_none());
    assert!(cache.recall(1, dark, wrong).is_none());
    let other = "~~~mermaid\nsequenceDiagram\n A->>\n~~~";
    assert!(cache.recall(1, light, other).is_none());
    assert!(cache.recall(1, light, "~~~mermaid\n~~~").is_none());
    assert_eq!(kind("```mermaid\n%% note\n\n graph;x\n```"), Some("graph"));
    // What a block showed last is only a name. The pictures are in one place,
    // and none is held beside the ones that count for the budget.
    let big = Picture {
        bytes: 15 << 20,
        ..picture
    };
    for i in 0..4 {
        let fence: Rc<str> = format!("~~~mermaid\npie\n \"{i}\" : 1\n~~~").into();
        cache.keep(light, fence.clone(), big.clone());
        cache.shows(10 + i, fence);
    }
    let held: usize = cache
        .entries
        .iter()
        .map(|(_, _, picture)| picture.bytes)
        .sum();
    assert!(held <= 40 << 20 && cache.entries.len() == 2);
    assert!(cache.recall(13, light, wrong).is_some());
    assert!(cache.recall(10, light, wrong).is_none());
    assert!(cache.recall(1, light, wrong).is_none());
}
