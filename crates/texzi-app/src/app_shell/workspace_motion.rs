use super::*;
use nsh_base::editor::EditorPosition;
use nsh_base::rich_editor::state::Affinity;
use nsh_base::rich_editor::view::RichReadingAnchor;
use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition};
use serde::{Deserialize, Serialize};

const LIBRARY_MOTION: f32 = 150.0;
const PAGE_MOTION: f32 = 90.0;
const DROP_FEEDBACK_MILLIS: u64 = 1_250;
const MIN_PERCENT: u16 = 60;
const MAX_PERCENT: u16 = 200;
const NORMAL_PERCENT: u16 = 100;

fn animate(duration: f32, animate_mount: bool) {
    if nsh_core::element::reduce_motion() {
        return;
    }
    let transition = LayoutTransition::new(LayoutCurve::EaseOut, duration);
    nsh_core::element::animate_layout(LayoutAnimation {
        create: animate_mount.then_some(transition),
        update: Some(transition),
        delete: animate_mount.then_some(transition),
    });
}

pub(super) fn library_transition() {
    animate(LIBRARY_MOTION, true);
}

pub(super) struct PageZoom {
    percent: Signal<u16>,
    sequence: Stored<u64>,
}

impl PageZoom {
    pub(super) fn new() -> Self {
        Self {
            percent: signal(NORMAL_PERCENT),
            sequence: stored(0),
        }
    }

    pub(super) fn scale(&self) -> f32 {
        self.percent() as f32 / NORMAL_PERCENT as f32
    }

    pub(super) fn percent(&self) -> u16 {
        self.percent.get()
    }

    pub(super) fn restore_percent(&self, percent: u16) {
        self.percent.set(percent.clamp(MIN_PERCENT, MAX_PERCENT));
    }
}

#[derive(Clone, Copy)]
pub(super) enum Zoom {
    In,
    Out,
    Reset,
}

fn zoom_percent(current: u16, command: Zoom) -> u16 {
    match command {
        Zoom::In => (current + 10).min(MAX_PERCENT),
        Zoom::Out => current.saturating_sub(10).max(MIN_PERCENT),
        Zoom::Reset => NORMAL_PERCENT,
    }
}

enum ReadingAnchor {
    Source {
        position: EditorPosition,
        offset: f32,
    },
    Rich(RichReadingAnchor),
}

/// Model coordinates and a viewport offset, independent of the original native view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum PortableReadingAnchor {
    Source {
        line: u32,
        column: u32,
        offset: f32,
    },
    /// A position in the ordinary display. It means the same after the caret
    /// has moved, and in another view.
    Rich {
        position: usize,
        downstream: Option<bool>,
        offset: f32,
    },
}

impl PortableReadingAnchor {
    pub(super) fn capture_for_recovery(doc: &Document) -> Option<Self> {
        if doc.displayed_rich() {
            let anchor = doc
                .rich_reference
                .api::<RichEditorApi>()?
                .reading_anchor_without_tail()?;
            return Some(Self::Rich {
                position: doc.gate.plain_position(anchor.position())?,
                downstream: anchor
                    .text_affinity()
                    .map(|affinity| affinity == Affinity::Downstream),
                offset: anchor.viewport_offset(),
            });
        }
        let api = doc.reference.api::<EditorApi>()?;
        let ReadingAnchor::Source { position, offset } = source_anchor(&api)? else {
            return None;
        };
        Some(Self::Source {
            line: position.line,
            column: position.column,
            offset,
        })
    }

    pub(super) fn restore(&self, doc: &Document) -> bool {
        match *self {
            Self::Source {
                line,
                column,
                offset,
            } if !doc.displayed_rich() && offset.is_finite() => {
                let Some(api) = doc.reference.api::<EditorApi>() else {
                    return false;
                };
                let position = EditorPosition::new(line, column);
                if api.offset_to_position(api.position_to_offset(position)) != position {
                    return false;
                }
                restore_anchor(doc, &ReadingAnchor::Source { position, offset })
            }
            Self::Rich {
                position,
                downstream,
                offset,
            } if doc.displayed_rich() && offset.is_finite() => {
                let affinity = downstream.map(|next| {
                    if next {
                        Affinity::Downstream
                    } else {
                        Affinity::Upstream
                    }
                });
                let Some(position) = doc.gate.shown_position(position) else {
                    return false;
                };
                doc.rich_reference
                    .api::<RichEditorApi>()
                    .is_some_and(|api| {
                        api.restore_document_reading_position(position, affinity, offset)
                    })
            }
            _ => false,
        }
    }
}

fn source_anchor(api: &EditorApi) -> Option<ReadingAnchor> {
    let position = api.visible_range().start;
    let offset = api.viewport_row_top(position)?;
    Some(ReadingAnchor::Source { position, offset })
}

fn restore_anchor(doc: &Document, anchor: &ReadingAnchor) -> bool {
    match *anchor {
        ReadingAnchor::Source { position, offset } => {
            let Some(api) = doc.reference.api::<EditorApi>() else {
                return false;
            };
            let Some(now) = api.viewport_row_top(position) else {
                return false;
            };
            let previous = api.scroll_offset();
            api.set_scroll_offset(Point::new(
                previous.x,
                px((previous.y.0 + now - offset).max(0.0)),
            ));
        }
        ReadingAnchor::Rich(anchor) => {
            let Some(api) = doc.rich_reference.api::<RichEditorApi>() else {
                return false;
            };
            return api.restore_reading_anchor(anchor);
        }
    }
    true
}

pub(super) fn page_zoom(shell: &Rc<Shell>, command: Zoom) -> bool {
    let Some(doc) = shell.current() else {
        return false;
    };
    if doc.large.is_some()
        || doc.gate.busy()
        || shell.modal.get()
        || shell.handoff_pending.get()
        || shell.panel_composing()
    {
        return false;
    }
    let previous = doc.page_zoom.percent.get_untracked();
    let next = zoom_percent(previous, command);
    if next == previous {
        return true;
    }
    let rich = doc.displayed_rich();
    let anchor = if rich {
        doc.rich_reference
            .api::<RichEditorApi>()
            .and_then(|api| api.reading_anchor().map(ReadingAnchor::Rich))
    } else {
        doc.reference
            .api::<EditorApi>()
            .and_then(|api| source_anchor(&api))
    };
    let revision = doc.source.snapshot().ok().map(|snapshot| snapshot.revision);
    let sequence = doc.page_zoom.sequence.get().wrapping_add(1);
    doc.page_zoom.sequence.replace(sequence);
    animate(PAGE_MOTION, false);
    doc.page_zoom.percent.set(next);
    if let (Some(anchor), Some(revision)) = (anchor, revision) {
        let active = Rc::downgrade(shell);
        let doc = Rc::downgrade(&doc);
        let current = move || {
            let (shell, doc) = active.upgrade().zip(doc.upgrade())?;
            if doc.page_zoom.sequence.get() != sequence
                || shell.handoff_pending.get()
                || doc.displayed_rich() != rich
                || !shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                || !doc
                    .source
                    .snapshot()
                    .is_ok_and(|current| current.revision == revision)
            {
                return None;
            }
            Some(doc)
        };
        shell.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if let Some(doc) = current()
                    && !restore_anchor(&doc, &anchor)
                {
                    // Rich layout can provide the position only after its visible
                    // blocks are shaped. Keep this retry bounded to one frame.
                    let _ = next_frame().await;
                    if let Some(doc) = current() {
                        restore_anchor(&doc, &anchor);
                    }
                }
            });
        });
    }
    true
}

#[path = "file_drop_plan.rs"]
mod file_drop_plan;
pub(super) use file_drop_plan::{Outcome as DropOutcome, Plan as DropPlan};

pub(super) fn drop_blocker(shell: &Shell) -> Option<&'static str> {
    if shell.modal.get() {
        Some(crate::i18n::text(
            "drop.finishOrCloseTheCurrentDroppingFiles",
        ))
    } else if shell.handoff_pending.get() {
        Some(crate::i18n::text("drop.waitForTheWindowToDroppingFiles"))
    } else if shell.panel_composing() || shell.current().is_some_and(|doc| doc.gate.busy()) {
        Some(crate::i18n::text(
            "drop.finishOrCancelTextCompositionDroppingFiles",
        ))
    } else {
        None
    }
}

pub(super) fn bind_drop_admission(shell: &Rc<Shell>) -> impl Fn(&Bounds<Points>) + use<> {
    let anchor = shell.draft_dialog_host;
    let updated = stored(None::<nsh_core::NodeId>);
    let available = Arc::new(AtomicBool::new(false));
    let gate = available.clone();
    let cache = shell.library_drop.probe.clone();
    let probe: nsh_platform_windows::FileDropPolicy = Arc::new(move |uris| cache.begin(uris));
    let shell = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = shell.upgrade() else {
            gate.store(false, Ordering::Release);
            return;
        };
        // Native surface hit-testing owns modal windows. The shared flag
        // carries the app's other live input/hand-off gates.
        let open = !shell.handoff_pending.get()
            && !shell.panel_composing()
            && !shell.current().is_some_and(|doc| doc.gate.busy());
        gate.store(open, Ordering::Release);
    });
    move |_: &Bounds<Points>| {
        let Some(node) = anchor.node() else { return };
        if updated.replace(Some(node)) == Some(node) {
            return;
        }
        let available = available.clone();
        let probe = probe.clone();
        spawn(async move {
            let registered = run_on_main_thread(move || {
                nsh_platform_windows::set_file_drop_admission(node, available, probe)
            })
            .await;
            if anchor.node() == Some(node) && !matches!(registered, Ok(true)) {
                updated.replace(None);
            }
        });
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum DropTarget {
    Library,
    Directory(PathBuf),
}

#[derive(Default)]
struct DropProbe {
    current: std::sync::Mutex<Option<DropProbeResult>>,
}

struct DropProbeResult {
    id: Arc<()>,
    uris: Arc<[String]>,
    offer: Option<file_drop_plan::Offer>,
}

impl DropProbe {
    fn begin(self: &Arc<Self>, uris: Vec<String>) -> nsh_platform_windows::FileDropInspection {
        let id = Arc::new(());
        let uris: Arc<[String]> = uris.into();
        if let Ok(mut current) = self.current.lock() {
            current.replace(DropProbeResult {
                id: id.clone(),
                uris: uris.clone(),
                offer: None,
            });
        }
        let probe = self.clone();
        Box::new(move || {
            let offer = DropPlan::inspect(&uris).offer();
            let allowed = offer.allowed;
            if let Ok(mut current) = probe.current.lock()
                && let Some(current) = current
                    .as_mut()
                    .filter(|current| Arc::ptr_eq(&current.id, &id))
            {
                current.offer = Some(offer);
            }
            allowed
        })
    }

    fn offer(&self, uris: &[String]) -> Option<file_drop_plan::Offer> {
        let current = self.current.try_lock().ok()?;
        current
            .as_ref()
            .filter(|current| current.uris.as_ref() == uris)?
            .offer
            .clone()
    }
}

const DROP_CHECK_REFRESH: std::time::Duration = std::time::Duration::from_millis(32);

fn refresh_drop_offer(shell: &Rc<Shell>, ticket: u64) {
    if shell.library_drop.update.get() != ticket {
        return;
    }
    let Some(DropStatus::Over {
        target,
        uris,
        offer: None,
    }) = shell.library_drop.status.get_untracked()
    else {
        return;
    };
    if let Some(offer) = shell.library_drop.probe.offer(&uris) {
        shell.library_drop.set(Some(DropStatus::Over {
            target,
            uris,
            offer: Some(offer),
        }));
    } else {
        let weak = Rc::downgrade(shell);
        set_timeout(DROP_CHECK_REFRESH, move || {
            if let Some(shell) = weak.upgrade() {
                refresh_drop_offer(&shell, ticket);
            }
        });
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum DropStatus {
    Over {
        target: DropTarget,
        uris: Arc<[String]>,
        offer: Option<file_drop_plan::Offer>,
    },
    Result {
        label: String,
        color: &'static str,
    },
}

pub(super) struct LibraryDrop {
    status: Signal<Option<DropStatus>>,
    update: Stored<u64>,
    probe: Arc<DropProbe>,
}

impl LibraryDrop {
    pub(super) fn new() -> Self {
        Self {
            status: signal(None),
            update: stored(0),
            probe: Arc::new(DropProbe::default()),
        }
    }

    fn set(&self, status: Option<DropStatus>) -> u64 {
        let update = self.update.get().wrapping_add(1);
        self.update.replace(update);
        self.status.set(status);
        update
    }

    fn shows(&self, target: &DropTarget, allowed: bool, blocked: bool) -> bool {
        self.status.with(|status| match status {
            Some(DropStatus::Over {
                target: current,
                offer,
                ..
            }) if target == current || matches!(target, DropTarget::Library) => {
                if blocked {
                    !allowed
                } else {
                    offer.as_ref().is_some_and(|offer| offer.allowed == allowed)
                }
            }
            _ => false,
        })
    }
}

pub(super) fn drop_zone(shell: Rc<Shell>, target: DropTarget, element: View) -> View {
    let enter = shell.clone();
    let entering = target.clone();
    let leave = shell.clone();
    let leaving = target.clone();
    let valid = shell.clone();
    let invalid = shell.clone();
    let painted = target.clone();
    let drop = shell.clone();
    element
        .on_file_drag_enter(move |event: &FileDragEvent| {
            let uris: Arc<[String]> = event.uris.clone().into();
            let offer = enter.library_drop.probe.offer(&uris);
            let ticket = enter.library_drop.set(Some(DropStatus::Over {
                target: entering.clone(),
                uris,
                offer,
            }));
            refresh_drop_offer(&enter, ticket);
        })
        .on_file_drag_leave(move || {
            if leave.library_drop.status.with_untracked(|status| {
                matches!(status, Some(DropStatus::Over { target, .. }) if *target == leaving)
            }) {
                leave.library_drop.set(None);
            }
        })
        .on_file_drop(move |event: &FileDropEvent| {
            let (label, color) = drop.open_dropped(&event.uris).summary();
            let update = drop
                .library_drop
                .set(Some(DropStatus::Result { label, color }));
            let drop = Rc::downgrade(&drop);
            set_timeout(
                std::time::Duration::from_millis(DROP_FEEDBACK_MILLIS),
                move || {
                    if let Some(shell) = drop.upgrade()
                        && shell.library_drop.update.get() == update
                    {
                        shell.library_drop.set(None);
                    }
                },
            );
        })
        .child(when(
            move || {
                valid
                    .library_drop
                    .shows(&painted, true, drop_blocker(&valid).is_some())
            },
            || feedback_border("iris"),
        ))
        .child(when(
            move || {
                invalid
                    .library_drop
                    .shows(&target, false, drop_blocker(&invalid).is_some())
            },
            || feedback_border("error-fg"),
        ))
}

fn feedback_border(token: &'static str) -> View {
    view()
        .absolute()
        .left_0()
        .top_0()
        .right_0()
        .bottom_0()
        .border(px(2.0))
        .border_color(move || color(token))
        .rounded(px(6.0))
        .pointer_events(PointerEvents::None)
        .accessible(false)
}

pub(super) fn drop_feedback(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        let status = shell.library_drop.status.get()?;
        let (label, color_token) = match status {
            DropStatus::Over { target, offer, .. } => {
                if let Some(reason) = drop_blocker(&shell) {
                    (reason.to_owned(), "error-fg")
                } else if let Some(offer) = offer {
                    if offer.allowed {
                        let mut label = offer.hint;
                        if matches!(target, DropTarget::Directory(_)) {
                            label.push_str(crate::i18n::text("drop.originalFileLocationPreserved"));
                        }
                        (label, "ink-1")
                    } else {
                        (offer.hint, "error-fg")
                    }
                } else {
                    (
                        crate::i18n::text("drop.checkingDroppedItems").into(),
                        "ink-2",
                    )
                }
            }
            DropStatus::Result { label, color } => (label, color),
        };
        Some(
            local_glass_surface(px(7.0))
                .absolute()
                .left(px(metric("rail") + 8.0))
                .bottom(px(35.0))
                .max_w(px(260.0))
                .z_index(16)
                .px(px(9.0))
                .py(px(5.0))
                .pointer_events(PointerEvents::None)
                .child(
                    text(label)
                        .accessible(true)
                        .number_of_lines(2)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(font_size("meta")))
                        .text_color(move || color(color_token)),
                ),
        )
    })
}

pub(super) fn cancel_drop(shell: &Shell) -> bool {
    if shell
        .library_drop
        .status
        .with_untracked(|value| matches!(value, Some(DropStatus::Over { .. })))
    {
        shell.library_drop.set(None);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::rich_editor::view::rich_editor;
    use nsh_core::{
        Core, EventKind, EventPayload, MountItem, NodeId,
        element::{Environment, JsEvent, Root},
        platform::Os,
    };
    use nsh_platform_windows::DWriteTextEngine;

    #[test]
    fn zoom_steps_reverse_and_respect_the_page_limits() {
        assert_eq!(zoom_percent(100, Zoom::In), 110);
        assert_eq!(zoom_percent(110, Zoom::Out), 100);
        assert_eq!(zoom_percent(MIN_PERCENT, Zoom::Out), MIN_PERCENT);
        assert_eq!(zoom_percent(MAX_PERCENT, Zoom::In), MAX_PERCENT);
        assert_eq!(zoom_percent(MAX_PERCENT, Zoom::Reset), NORMAL_PERCENT);
    }

    #[test]
    fn drop_advertisement_does_not_accept_nonlocal_scheme_or_remote_share() {
        use file_drop_plan::local_path;
        assert!(local_path("file:///D:/%E6%96%87%E6%A1%A3%20%E6%B5%8B%E8%AF%95.md").is_some());
        assert!(local_path("file://files.example/test.md").is_none());
        assert!(local_path("https://example.test/test.md").is_none());
    }

    const RTL: &str = "שלום עולם טקסט ארוך לקריאה בשורות עם עטיפה חזותית ";
    const READING_PROBE: &str = "测试富文阅读位置";

    thread_local! {
        static READING_STEP: Cell<u8> = const { Cell::new(0) };
    }

    #[component]
    fn ReadingWorkbench() -> impl IntoElement {
        let rtl = RTL.repeat(8);
        let markdown = format!(
            "| 首列 | 第二列 |\n| --- | --- |\n| 邻表 | 内容 |\n\n{rtl}\n\n{}",
            "后续有足够的可滚动内容保留选区。\n\n".repeat(18),
        );
        let source = NativeView::fixture(&markdown);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        let session = gate.session();
        let edit = session.clone();
        let view_ref = component_ref::<nsh_base::rich_editor::view::RichEditor>();
        let font = signal(14.0);
        let saved = stored(None::<RichReadingAnchor>);
        let basis = source.snapshot().unwrap().revision;
        let selection = session.state().selection().head();
        view()
            .size_full()
            .child(
                rich_editor()
                    .editor(session)
                    .component_ref(&view_ref)
                    .classes(move || crate::app::rich_classes_for_editor(false, false, font.get()))
                    .flex_1()
                    .min_h(px(0.0)),
            )
            .child(view().absolute().label(READING_PROBE).on_press(move || {
                let api = view_ref.api::<RichEditorApi>().unwrap();
                let first = edit.state().doc().child(0).node_size();
                let start = first + 1;
                match READING_STEP.get() {
                    0 => {
                        let table_y = (1..first)
                            .find_map(|pos| edit.coords_at_pos(pos))
                            .unwrap()
                            .origin
                            .y
                            .0;
                        api.set_scroll_top(table_y + 2.0);
                    }
                    1 => {
                        let table_anchor = api.reading_anchor().unwrap();
                        assert!(table_anchor.position() < start);
                        let upper = edit.coords_at_pos(start).unwrap().origin.y.0;
                        let (next, lower) = (start + 1..start + rtl.encode_utf16().count())
                            .filter_map(|pos| edit.coords_at_pos(pos).map(|area| (pos, area)))
                            .find(|(_, area)| area.origin.y.0 > upper + 0.1)
                            .unwrap();
                        let shaped: Vec<_> = (next..next + 14)
                            .filter_map(|position| edit.coords_at_pos(position))
                            .take_while(|area| (area.origin.y.0 - lower.origin.y.0).abs() < 0.1)
                            .collect();
                        assert!(
                            shaped
                                .windows(2)
                                .any(|pair| pair[1].origin.x < pair[0].origin.x),
                            "expected shaped RTL text"
                        );
                        api.set_scroll_top(lower.origin.y.0 + 3.0);
                    }
                    2 => {
                        let anchor = api.reading_anchor().unwrap();
                        assert!(anchor.position() > start);
                        assert!((anchor.viewport_offset() + 3.0).abs() < 1.1);
                        saved.replace(Some(anchor));
                        font.set(18.0);
                    }
                    3 => {
                        let anchor = saved.get().unwrap();
                        assert!(api.restore_reading_anchor(anchor));
                    }
                    4 => {
                        let anchor = saved.get().unwrap();
                        let reading_top = edit.coords_at_pos(anchor.position()).unwrap().origin.y.0;
                        assert!(
                            (reading_top - api.scroll_top() - anchor.viewport_offset()).abs() < 1.1
                        );
                        assert_eq!(edit.state().selection().head(), selection);
                        assert_eq!(source.snapshot().unwrap().revision, basis);
                    }
                    _ => unreachable!(),
                }
                READING_STEP.set(READING_STEP.get() + 1);
            }))
    }

    fn settle(core: &mut Core<DWriteTextEngine>, probe: &mut Option<NodeId>) {
        for _ in 0..16 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::ViewProps { id, props } = item
                        && props.accessibility.label.as_deref() == Some(READING_PROBE)
                    {
                        *probe = Some(id);
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn directwrite_zoom_preserves_wrapped_rtl_anchor_next_to_table() {
        READING_STEP.set(0);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        let window = Size::new(px(250.0), px(210.0));
        let mut core = Core::new(DWriteTextEngine::default(), window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<ReadingWorkbench>(|| ()));
        let mut probe = None;
        settle(&mut core, &mut probe);
        for _ in 0..5 {
            assert!(core.component_event(probe.unwrap(), EventKind::Press, &EventPayload::None));
            settle(&mut core, &mut probe);
        }
        assert_eq!(READING_STEP.get(), 5);
    }
}
