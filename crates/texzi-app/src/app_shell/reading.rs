//! Model positions shared by view restoration and user bookmarks. All byte
//! offsets refer to normalized Store source, never UTF-16 layout coordinates.
use super::*;
use file_location::FileIdentity;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use texzi_document::Body;
use texzi_markdown::outline::Entry;
use workspace_motion::PortableReadingAnchor as Anchor;

type Hash = [u8; 32];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Place {
    pub(super) byte: usize,
    pub(super) line: usize,
    within: usize,
    bytes: usize,
    stamp: Option<Hash>,
    line_hash: Hash,
    previous: Option<Hash>,
    next: Option<Hash>,
    pub(super) headings: Vec<String>,
}

fn digest(body: &Body, range: Range<usize>) -> Hash {
    let mut hash = Sha256::new();
    for text in body.source().byte_slice(range).chunks() {
        hash.update(text.as_bytes());
    }
    hash.finalize().into()
}

fn line_digest(body: &Body, line: usize) -> Option<Hash> {
    let mut range = body.logical_line_bytes(line)?;
    if range.end > range.start && body.source().byte(range.end - 1) == b'\n' {
        range.end -= 1
    }
    Some(digest(body, range))
}

fn section(entries: &[Entry], byte: usize) -> Vec<String> {
    let mut result = Vec::new();
    let mut entry = entries
        .partition_point(|e| e.span.start <= byte)
        .checked_sub(1);
    while let Some(i) = entry {
        result.push(entries[i].title.chars().take(120).collect());
        entry = entries[i].parent;
    }
    result.reverse();
    result
}

impl Place {
    pub(super) fn at(body: &Body, byte: usize, entries: &[Entry], full: bool) -> Option<Self> {
        let rope = body.source();
        let line = rope.try_byte_to_line(byte).ok()?;
        let start = rope.line_to_byte(line);
        if rope.char_to_byte(rope.byte_to_char(byte)) != byte {
            return None;
        }
        let within = byte - start;
        Some(Self {
            byte,
            line,
            within,
            bytes: body.len_bytes(),
            stamp: full.then(|| digest(body, 0..body.len_bytes())),
            line_hash: line_digest(body, line)?,
            previous: line.checked_sub(1).and_then(|i| line_digest(body, i)),
            next: line_digest(body, line + 1),
            headings: section(entries, byte),
        })
    }

    // An unchanged version can retain a position even among duplicates.
    // Otherwise require a unique matching line under the original headings,
    // using adjacent lines only to break ties, never proximity.
    pub(super) fn resolve(&self, body: &Body, entries: &[Entry]) -> Option<usize> {
        let candidate = |line: usize| {
            let range = body.logical_line_bytes(line)?;
            let byte = range.start.checked_add(self.within)?;
            if byte > range.end
                || line_digest(body, line)? != self.line_hash
                || body.source().char_to_byte(body.source().byte_to_char(byte)) != byte
                || (!self.headings.is_empty() && section(entries, byte) != self.headings)
            {
                return None;
            }
            Some(byte)
        };
        let adjacent = |line: usize| {
            line.checked_sub(1).and_then(|i| line_digest(body, i)) == self.previous
                && line_digest(body, line + 1) == self.next
        };
        if self.bytes == body.len_bytes()
            && candidate(self.line) == Some(self.byte)
            && self.stamp.map_or_else(
                || adjacent(self.line),
                |stamp| digest(body, 0..body.len_bytes()) == stamp,
            )
        {
            return Some(self.byte);
        }
        let mut exact = None;
        let mut unique = None;
        let mut repeated = false;
        for i in 0..body.logical_line_count() {
            if let Some(byte) = candidate(i) {
                if unique.replace(byte).is_some() {
                    repeated = true
                }
                if adjacent(i) && exact.replace(byte).is_some() {
                    return None;
                }
            }
        }
        if repeated { exact } else { unique }
    }
}

pub(super) fn outline(doc: &Document, explicit: bool) -> Arc<[Entry]> {
    if doc.is_markdown()
        && let Ok(analysis) = doc.source.markdown_analysis()
        && let Some(Ok((entries, _))) = analysis
            .ready_outline()
            .or_else(|| explicit.then(|| analysis.outline()))
    {
        return entries;
    }
    Arc::from([])
}

pub(super) fn identity(doc: &Document) -> Option<FileIdentity> {
    doc.source
        .save_baseline_identity()
        .map(|id| FileIdentity::Wide {
            volume: id.volume,
            file: id.file,
        })
}

fn model_byte(doc: &Document, anchor: &Anchor) -> Option<usize> {
    let snap = doc.source.snapshot().ok()?;
    match *anchor {
        Anchor::Source { line, column, .. } => {
            let r = &snap.rope;
            let first = r.try_line_to_char(line as usize).ok()?;
            let pos = r
                .try_utf16_cu_to_char(r.char_to_utf16_cu(first) + column as usize)
                .ok()?;
            (r.char_to_line(pos) == line as usize
                && r.char_to_utf16_cu(pos) == r.char_to_utf16_cu(first) + column as usize)
                .then(|| r.char_to_byte(pos))
        }
        Anchor::Rich { position, .. } => doc
            .gate
            .with_plain_projection(snap.revision, |p| p.source_position(position))
            .flatten(),
    }
}

fn project(doc: &Document, byte: usize, offset: f32) -> Option<Anchor> {
    let snap = doc.source.snapshot().ok()?;
    if doc.displayed_rich() {
        let position = doc
            .gate
            .with_plain_projection(snap.revision, |p| p.nearest_rich_position(byte))
            .flatten()?;
        Some(Anchor::Rich {
            position,
            downstream: Some(true),
            offset,
        })
    } else {
        let r = &snap.rope;
        let line = r.try_byte_to_line(byte).ok()?;
        let column =
            r.char_to_utf16_cu(r.byte_to_char(byte)) - r.char_to_utf16_cu(r.line_to_char(line));
        Some(Anchor::Source {
            line: line.try_into().ok()?,
            column: column.try_into().ok()?,
            offset,
        })
    }
}
fn y(anchor: &Anchor) -> f32 {
    match *anchor {
        Anchor::Rich { offset, .. } | Anchor::Source { offset, .. } => offset,
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    identity: Option<FileIdentity>,
    place: Place,
}
impl Saved {
    pub(super) fn capture(doc: &Document, anchor: &Anchor) -> Option<Self> {
        let byte = model_byte(doc, anchor)?;
        let (snap, _) = doc.source.search_snapshot().ok()?;
        Some(Self {
            identity: identity(doc),
            place: Place::at(&snap.body, byte, &outline(doc, false), false)?,
        })
    }
}
#[derive(Default)]
pub(super) struct State {
    pending: RefCell<Option<Request>>,
}

struct SplitCaret {
    second: Weak<Document>,
    retained_row: Option<Anchor>,
    queued: Cell<bool>,
}

impl SplitCaret {
    fn still_at_origin(&self, api: &EditorApi, top: f32) -> bool {
        // Rewrapping can change the absolute offset while leaving the
        // retained row in place. Compare that row, even if partly clipped.
        match self.retained_row {
            Some(Anchor::Source {
                line,
                column,
                offset,
            }) => api
                .viewport_row_top(nsh_base::editor::EditorPosition::new(line, column))
                .is_some_and(|current| (current - offset).abs() <= 0.5),
            None => top.abs() <= 0.5,
            Some(Anchor::Rich { .. }) => false,
        }
    }
}

struct Request {
    anchor: Anchor,
    saved: Option<Saved>,
    resolved: bool,
    split_caret: Option<SplitCaret>,
    snapshot: (u64, u64),
    top: Option<f32>,
}

impl State {
    pub(super) fn waiting(&self, doc: &Document) -> Option<(Anchor, Option<Saved>)> {
        let pending = self.pending.borrow();
        let req = pending.as_ref()?;
        let snap = doc.source.snapshot().ok()?;
        (req.snapshot == (snap.revision, snap.view_epoch))
            .then(|| (req.anchor.clone(), req.saved.clone()))
    }

    pub(super) fn queue(&self, doc: &Document, anchor: Anchor, saved: Option<Saved>) {
        self.pending
            .replace(doc.source.snapshot().ok().map(|s| Request {
                anchor,
                saved,
                resolved: false,
                split_caret: None,
                snapshot: (s.revision, s.view_epoch),
                top: None,
            }));
    }
}

#[derive(Debug)]
enum Failure {
    Identity,
    Missing,
    Projection,
    InvalidPosition,
}

#[derive(Clone)]
pub(super) struct Notice {
    owner: Weak<Document>,
    snapshot: (u64, u64),
}

impl Notice {
    pub(super) fn matches(&self, doc: &Document) -> bool {
        std::ptr::eq(self.owner.as_ptr(), doc)
            && doc.reading.pending.borrow().is_none()
            && doc
                .source
                .snapshot()
                .is_ok_and(|s| (s.revision, s.view_epoch) == self.snapshot)
    }
}

pub(super) fn watch_notice(shell: &Rc<Shell>) {
    let weak = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = weak.upgrade() else { return };
        let Some(previous) = shell.reading_notice.get() else {
            return;
        };
        if !shell.notice.with(String::is_empty)
            || !shell.current().is_some_and(|d| {
                d.source.track();
                previous.matches(&d)
            })
        {
            shell
                .notifications
                .dismiss_source(super::notifications::READING);
            shell.reading_notice.set(None);
        }
    });
}

pub(super) fn capture_mode(doc: &Document) -> Option<(u64, usize, f32)> {
    let anchor = Anchor::capture_for_recovery(doc)?;
    let byte = model_byte(doc, &anchor)?;
    Some((doc.source.snapshot().ok()?.revision, byte, y(&anchor)))
}
pub(super) fn restore_mode(doc: &Document, location: Option<(u64, usize, f32)>) -> bool {
    location.is_some_and(|(revision, byte, offset)| {
        doc.source.snapshot().is_ok_and(|s| s.revision == revision)
            && project(doc, byte, offset).is_some_and(|a| a.restore(doc))
    })
}

/// A split creates new source viewports at different widths. Carry a
/// document byte and an inset, never the retiring editor's scroll distance.
pub(super) struct SplitLocation {
    revision: u64,
    byte: usize,
    inset: f32,
    caret: bool,
}

impl SplitLocation {
    pub(super) fn capture(doc: &Document) -> Option<Self> {
        if let Some(inset) = doc.viewport_caret_top() {
            let snap = doc.gate.selection_view().snapshot().ok()?;
            let byte = snap.selections.ranges.get(snap.selections.primary)?.1;
            return Some(Self {
                revision: snap.revision,
                byte,
                inset,
                caret: true,
            });
        }
        let (revision, byte, inset) = capture_mode(doc)?;
        Some(Self {
            revision,
            byte,
            inset,
            caret: false,
        })
    }

    pub(super) fn queue(&self, doc: &Document, second: &Rc<Document>, retained: bool) {
        // The retained editor protects its first row during reflow. Only
        // intervene if a previously visible caret must also stay in view.
        let retained_row = if retained {
            let Some(row) = Anchor::capture_for_recovery(doc).filter(|_| self.caret) else {
                return;
            };
            Some(row)
        } else {
            None
        };
        let Ok(snap) = doc.source.snapshot() else {
            return;
        };
        if snap.revision != self.revision || doc.displayed_rich() {
            return;
        }
        let Some(anchor) = project(doc, self.byte, self.inset) else {
            return;
        };
        doc.retained_scroll.set(None);
        doc.source_anchor.set(None);
        doc.reading.pending.replace(Some(Request {
            anchor,
            saved: None,
            resolved: true,
            split_caret: (self.caret
                && snap
                    .selections
                    .ranges
                    .get(snap.selections.primary)
                    .is_some_and(|range| range.1 == self.byte))
            .then(|| SplitCaret {
                second: Rc::downgrade(second),
                retained_row,
                queued: Cell::new(false),
            }),
            snapshot: (snap.revision, snap.view_epoch),
            // Newly mounted editors start at zero. In a retained pane the
            // same row can acquire a different absolute scroll offset.
            top: (!retained).then_some(0.),
        }));
    }
}

/// One anchor per mounted view. A changed scroll, a changed selection, or
/// composition starts a new reading position rather than fighting the user.
struct Frame {
    anchor: nsh_base::rich_editor::view::RichReadingAnchor,
    top: f32,
    revision: u64,
    epoch: u64,
    /// The anchor counts in this display.
    display: u64,
    tracked: Option<Rc<RefCell<crate::editor_owner::SearchScope>>>,
}
fn track(doc: &Document, anchor: &Anchor) -> Option<Rc<RefCell<crate::editor_owner::SearchScope>>> {
    let end = model_byte(doc, anchor)?;
    let snap = doc.source.snapshot().ok()?;
    let start = snap
        .rope
        .char_to_byte(snap.rope.byte_to_char(end).checked_sub(1)?);
    doc.source.freeze_search_scope(&[(start, end)]).ok()
}

fn resolve(doc: &Document, request: &Request) -> Result<Anchor, Failure> {
    let anchor = &request.anchor;
    if !y(anchor).is_finite() {
        return Err(Failure::InvalidPosition);
    }
    let Some(saved) = &request.saved else {
        if model_byte(doc, anchor).is_none() {
            return Err(Failure::InvalidPosition);
        }
        return Ok(anchor.clone());
    };
    if saved.identity.is_some() && saved.identity != identity(doc) {
        return Err(Failure::Identity);
    }
    let (snapshot, _) = doc
        .source
        .search_snapshot()
        .map_err(|_| Failure::Projection)?;
    let byte = saved
        .place
        .resolve(
            &snapshot.body,
            &outline(doc, !saved.place.headings.is_empty()),
        )
        .ok_or(Failure::Missing)?;
    if model_byte(doc, anchor) == Some(byte) {
        Ok(anchor.clone())
    } else {
        project(doc, byte, y(anchor)).ok_or(Failure::Projection)
    }
}

pub(super) fn resume(shell: &Shell, doc: &Document) -> bool {
    let Some(mut request) = doc.reading.pending.take() else {
        return false;
    };
    if shell.reading_notice.with(|notice| {
        notice
            .as_ref()
            .is_some_and(|notice| std::ptr::eq(notice.owner.as_ptr(), doc))
    }) {
        shell
            .notifications
            .dismiss_source(super::notifications::READING);
        shell.reading_notice.set(None);
    }
    if doc.source.is_composing()
        || !doc
            .source
            .snapshot()
            .is_ok_and(|s| (s.revision, s.view_epoch) == request.snapshot)
        || doc.displayed_rich() != matches!(request.anchor, Anchor::Rich { .. })
    {
        return false;
    }
    let resolved = if request.resolved {
        Ok(request.anchor.clone())
    } else {
        resolve(doc, &request)
    };
    let anchor = match resolved.and_then(|anchor| {
        // Old records can predate the current file contents. A block atom
        // cannot start inside a textblock, even when its lines are culled.
        if let Anchor::Rich {
            position,
            downstream: None,
            ..
        } = &anchor
            && let Some(api) = doc.rich_reference.api::<RichEditorApi>()
            && let Some(position) = doc.gate.shown_position(*position)
            && api
                .selection_state()
                .doc()
                .resolve(position)
                .is_ok_and(|p| p.parent().is_textblock())
        {
            return Err(Failure::InvalidPosition);
        }
        Ok(anchor)
    }) {
        Ok(a) => a,
        Err(reason) => {
            log::debug!("reading recovery: {reason:?}");
            if let Some(active) = shell.current().filter(|d| std::ptr::eq(d.as_ref(), doc))
                && shell.notice.with(String::is_empty)
            {
                shell.notifications.reading_hint();
                shell.reading_notice.set(Some(Notice {
                    owner: Rc::downgrade(&active),
                    snapshot: request.snapshot,
                }));
            }
            return false;
        }
    };
    let top = if doc.displayed_rich() {
        doc.rich_reference
            .api::<RichEditorApi>()
            .filter(|a| !a.initial_scroll_pending())
            .map(|a| a.scroll_top())
    } else {
        doc.reference
            .api::<EditorApi>()
            .filter(|a| !a.initial_scroll_pending())
            .map(|a| a.scroll_offset().y.0)
    };
    if let Some(top) = top {
        if request
            .top
            .is_some_and(|previous| (top - previous).abs() > 0.5)
        {
            return false;
        }
        if let Some(caret) = request.split_caret {
            if !shell
                .visible_split()
                .is_some_and(|d| std::ptr::eq(Rc::as_ptr(&d), caret.second.as_ptr()))
            {
                return false;
            }
            let Some(api) = doc.reference.api::<EditorApi>() else {
                return false;
            };
            if !caret.still_at_origin(&api, top) {
                return false;
            }
            // A lower pane can be shorter than the old caret inset.
            api.reveal_primary_caret(Some(y(&anchor)));
            return true;
        }
        if anchor.restore(doc) {
            doc.retained_scroll.set(None);
            return true;
        }
        request.top = Some(top);
    }
    // Initial scrolling and individual text boxes arrive separately. Only a
    // later observed layout may resume this request, never a timer or a poll.
    log::debug!("reading recovery: waiting for layout");
    request.resolved = true;
    request.anchor = anchor;
    doc.reading.pending.replace(Some(request));
    false
}
struct SourceFrame {
    top: f32,
    revision: u64,
    offset: f32,
    tracked: Rc<RefCell<crate::editor_owner::SearchScope>>,
}
fn follow_source(
    shell: &Shell,
    doc: &Document,
    api: &EditorApi,
    previous: &RefCell<Option<SourceFrame>>,
    top: f32,
) {
    if doc.gate.busy() || doc.pending_mode.get().is_some() || shell.handoff_pending.get() {
        previous.take();
        return;
    }
    let pending = doc.reading.pending.borrow().is_some();
    if pending && (resume(shell, doc) || doc.reading.pending.borrow().is_some()) {
        previous.take();
        return;
    }
    if top <= 0.5 {
        previous.take();
        return;
    }
    let Ok((snapshot, _)) = doc.source.search_snapshot() else {
        return;
    };
    if let Some(old) = previous.take()
        && old.revision != snapshot.revision.0
        && (top - old.top).abs() < 0.5
        && api.viewport_caret_top().is_none()
        && let Ok(ranges) = old.tracked.borrow().ranges(snapshot.revision)
        && let [range] = ranges.as_slice()
        && let Some(anchor) = project(doc, range.end, old.offset)
    {
        anchor.restore(doc);
    }
    if let Some(anchor) = Anchor::capture_for_recovery(doc)
        && let Some(tracked) = track(doc, &anchor)
    {
        previous.replace(Some(SourceFrame {
            top: api.scroll_offset().y.0,
            revision: snapshot.revision.0,
            offset: y(&anchor),
            tracked,
        }));
    }
}
pub(super) fn bind(shell: &Rc<Shell>, doc: &Rc<Document>) {
    if !doc.editable_body_ready() {
        return;
    }
    let shell = Rc::downgrade(shell);
    let doc = doc.clone();
    let previous = Rc::new(RefCell::new(None::<Frame>));
    let source = RefCell::new(None::<SourceFrame>);
    let owner = Owner::current();
    let queued = Rc::new(Cell::new(false));
    effect(move || {
        let Some(shell) = shell.upgrade() else { return };
        if !doc.displayed_rich() {
            previous.take();
            if doc.source_editor_laid_out.get()
                && let Some(api) = doc.reference.api::<EditorApi>()
                && let Some(top) = api.observe_reading_top()
                // The outer editor body can lay out before the scroll viewport.
                // Subscribe only while restoring; ordinary scrolling stays cheap.
                && (doc.reading.pending.borrow().is_none() || api.paragraph_viewport().is_some())
            {
                // The retained pane has no mount signal, and at scroll zero
                // it need not observe text revisions. Wake on split changes
                // and track the text width only for this pending reflow.
                let split = shell.split.get();
                let pending = doc.reading.pending.borrow();
                if let Some(caret) = pending.as_ref().and_then(|r| r.split_caret.as_ref()) {
                    source.take();
                    let Some(second) = split.filter(|d| {
                        std::ptr::eq(Rc::as_ptr(d), caret.second.as_ptr())
                            && caret.still_at_origin(&api, top)
                    }) else {
                        drop(pending);
                        doc.reading.pending.take();
                        return;
                    };
                    // Width may stay capped. The new pane's layout, not a
                    // particular width delta, marks this split's first frame.
                    if !second.source_editor_laid_out.get()
                        || api.text_viewport_span().is_none()
                        || caret.queued.replace(true)
                    {
                        return;
                    }
                    let second = caret.second.clone();
                    let doc = doc.clone();
                    owner.run(|| {
                        spawn(async move {
                            let _ = next_frame().await;
                            if !doc
                                .reading
                                .pending
                                .borrow()
                                .as_ref()
                                .and_then(|r| r.split_caret.as_ref())
                                .is_some_and(|c| c.second.ptr_eq(&second))
                            {
                                return;
                            }
                            if doc.gate.busy()
                                || doc.pending_mode.get().is_some()
                                || shell.handoff_pending.get()
                            {
                                doc.reading.pending.take();
                                return;
                            }
                            resume(&shell, &doc);
                        })
                    });
                    return;
                }
                drop(pending);
                untracked(|| follow_source(&shell, &doc, &api, &source, top));
            }
            return;
        }
        source.take();
        let Some(node) = doc.auxiliary.rich_reading_view.get() else {
            return;
        };
        if doc.rich_reference.node() != Some(node) {
            return;
        }
        let Some(api) = doc.rich_reference.api::<RichEditorApi>() else {
            return;
        };
        let Some(top) = api.observe_reading_top(doc.reading.pending.borrow().is_some()) else {
            return;
        };
        // Initial scroll is settled. Freeze the observed top before yielding
        // to the layout frame, not after a user could already have scrolled.
        {
            let mut pending = doc.reading.pending.borrow_mut();
            if let Some(request) = pending.as_mut()
                && (*request.top.get_or_insert(top) - top).abs() > 0.5
            {
                // A later return to the original offset must not revive this request.
                pending.take();
                api.prepare_reading_layout(None);
            }
        }
        if top <= 0.5 && doc.reading.pending.borrow().is_none() {
            previous.take();
            return;
        }
        // Scroll, block layout and TextLayout arrive separately, and in
        // arbitrary order. Coalesce them before selecting the first visible
        // row. The mounted view owns this task, not each intermediate event.
        if queued.replace(true) {
            return;
        }
        let doc = doc.clone();
        let previous = previous.clone();
        let shell = Rc::downgrade(&shell);
        let queued = queued.clone();
        owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                queued.set(false);
                let Some(shell) = shell.upgrade() else { return };
                if !doc.displayed_rich()
                    || doc.rich_reference.node() != Some(node)
                    || doc.gate.busy()
                    || doc.pending_mode.get().is_some()
                    || shell.handoff_pending.get()
                {
                    previous.take();
                    return;
                }
                let Some(api) = doc.rich_reference.api::<RichEditorApi>() else {
                    return;
                };
                if api.initial_scroll_pending() {
                    return;
                }
                let top = api.scroll_top();
                let Some(visible) = api.reading_anchor() else {
                    return;
                };
                let pending = doc.reading.pending.borrow().is_some();
                if pending {
                    let restored = resume(&shell, &doc);
                    let pending = doc.reading.pending.borrow();
                    api.prepare_reading_layout(pending.as_ref().and_then(|request| {
                        match request.anchor {
                            Anchor::Rich { position, .. } if request.resolved => {
                                doc.gate.shown_position(position)
                            }
                            _ => None,
                        }
                    }));
                    if restored || pending.is_some() {
                        previous.take();
                        return;
                    }
                }
                if top <= 0.5 {
                    previous.take();
                    return;
                }
                let Ok((snap, epoch)) = doc.gate.selection_view().search_snapshot() else {
                    return;
                };
                let revision = snap.revision.0;
                let display = doc.gate.display_stamp();
                if let Some(mut old) = previous.take()
                    && (old.top - top).abs() < 0.5
                {
                    if old.revision == revision && old.epoch == epoch && old.display == display {
                        if old.anchor != visible && api.restore_reading_anchor(old.anchor) {
                            old.top = api.scroll_top();
                        }
                        previous.replace(Some(old));
                        return;
                    }
                    if old.revision != revision
                        && api.viewport_caret_top().is_none()
                        && let Some(scope) = old.tracked
                        && let Ok(ranges) = scope.borrow().ranges(snap.revision)
                        && let [range] = ranges.as_slice()
                        && let Some(anchor) = project(&doc, range.end, old.anchor.viewport_offset())
                    {
                        anchor.restore(&doc);
                    }
                }
                let anchor = if (api.scroll_top() - top).abs() < 0.5 {
                    visible
                } else if let Some(a) = api.reading_anchor() {
                    a
                } else {
                    return;
                };
                let tracked = doc
                    .gate
                    .plain_position(anchor.position())
                    .and_then(|position| {
                        track(
                            &doc,
                            &Anchor::Rich {
                                position,
                                downstream: Some(true),
                                offset: anchor.viewport_offset(),
                            },
                        )
                    });
                previous.replace(Some(Frame {
                    anchor,
                    top: api.scroll_top(),
                    revision,
                    epoch,
                    display,
                    tracked,
                }));
            })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn body(raw: &str) -> Body {
        Body::import_utf8(raw, Default::default())
    }
    fn entries(raw: &str) -> Vec<Entry> {
        texzi_markdown::outline::extract(raw).unwrap().0
    }

    #[test]
    fn relocate_below_insertions_and_never_guess_after_deletion_or_ambiguous_copies() {
        let original = "# 引用\n\n上文\n段落🙂目标\n下文\n\n# 其他\n\n段落🙂目标\n";
        let at = original.find("目标").unwrap();
        let place = Place::at(&body(original), at, &entries(original), true).unwrap();
        assert_eq!(place.resolve(&body(original), &entries(original)), Some(at));
        let shifted = format!("新增\n\n{original}");
        assert_eq!(
            place.resolve(&body(&shifted), &entries(&shifted)),
            shifted.find("目标")
        );
        let deleted = original.replacen("段落🙂目标\n", "", 1);
        assert_eq!(place.resolve(&body(&deleted), &entries(&deleted)), None);
        let duplicate = format!("{original}\n{original}");
        assert_eq!(place.resolve(&body(&duplicate), &entries(&duplicate)), None);
        let stored = serde_json::to_string(&place).unwrap();
        assert!(!stored.contains("段落"));
        assert_eq!(place, serde_json::from_str(&stored).unwrap());
        assert!(Place::at(&body(original), at - 1, &entries(original), true).is_none());
    }
}

#[cfg(test)]
pub(crate) fn hint(shell: &Shell) -> String {
    if shell
        .reading_notice
        .get()
        .is_some_and(|n| shell.current().is_some_and(|d| n.matches(&d)))
    {
        shell.notifications.reading_body()
    } else {
        String::new()
    }
}
