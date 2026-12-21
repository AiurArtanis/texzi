//! One synthetic editor, isolated process, one predeclared anchor. No text is logged.
use super::{Target, body_scope, rich_document, tick};
use crate::view::{NshView, WeakView};
use nsh_base::synthetic_cost::{self as cost, Phase};
use nsh_base::synthetic_rows::{self, Location};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

pub mod flow;

const SIZE: usize = 1_180_000;
const WORDS: [&str; 10] = ["", "X", "", "A", "AB", "ABC", "ABCD", "ABC", "AB", "A"];

pub struct Case {
    pub file: PathBuf,
    pub sha: &'static str,
    pub rich: bool,
    pub(super) code: usize,
    pub(super) anchor: usize,
    pub(super) count: usize,
    row: Row,
    run: Mutex<Run>,
}
#[derive(Clone, Copy, Debug)]
enum Row {
    Paragraph(usize),
    Single(usize, usize),
    Table(usize, usize),
}

fn parse(s: &str, root: PathBuf) -> Option<Case> {
    let mut parts = s.split('-');
    let shape = parts.next()?;
    let pos = match parts.next()? {
        "first" => 0,
        "mid" => 1,
        "last" => 2,
        _ => return None,
    };
    let rich = match parts.next()? {
        "rich" => true,
        "source" => false,
        _ => return None,
    };
    let count = match parts.next()? {
        "10" => 10,
        "200" => 200,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    let at = [34, 589997, 1179997][pos];
    let (sha, anchor, row) = match shape {
        "short" => (
            "49094af107c5bd8078ec1c02f854ea840c3e5173bc8d7c8542c20fcc2fe3596c",
            at,
            Row::Paragraph(at % 59),
        ),
        "single" => (
            "dbbaccd9600076c81b18e396c2c131b264ee9eac73cd112fffe13e7760f3e76a",
            at,
            Row::Single(at, [28, 529997, 1059997][pos]),
        ),
        "table" => (
            "5c31338d1e74c64459517d2c4a3cc27617b4bdf7ce85ce8f7e9fd82b67cdb593",
            [63, 590004, 1179997][pos],
            Row::Table([0, 9999, 19999][pos], [30, 30, 55][pos]),
        ),
        _ => return None,
    };
    let code = match shape {
        "short" => 0,
        "single" => 3,
        _ => 6,
    } + pos;
    Some(Case {
        code,
        file: root.join("fixtures").join(format!("{shape}.md")),
        sha,
        rich,
        anchor,
        count,
        row,
        run: Mutex::default(),
    })
}

static CASE: OnceLock<Option<Case>> = OnceLock::new();
pub fn active() -> Option<&'static Case> {
    CASE.get()?.as_ref()
}
pub fn configuration() -> Option<&'static Case> {
    CASE.get_or_init(|| {
        let s = std::env::var("TEXZI_SYNTHETIC_EDITS").ok()?;
        if std::env::var("TEXZI_SYNTHETIC_TRACE_FILE").as_deref() != Ok("1")
            || [
                "TEXZI_SYNTHETIC_CJK",
                "TEXZI_SYNTHETIC_WHEEL",
                "TEXZI_SYNTHETIC_CALIBRATION",
            ]
            .iter()
            .any(|k| std::env::var_os(k).is_some())
        {
            return None;
        }
        let case = parse(&s, super::enabled()?)?;
        use std::os::windows::fs::MetadataExt;
        for path in [case.file.parent()?, case.file.as_path()] {
            if path.symlink_metadata().ok()?.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        if case.count == 10 && std::env::var("TEXZI_SYNTHETIC_EDIT_STAGES").as_deref() == Ok("1") {
            let _ = cost::RECORD.set(note);
        }
        let _ = synthetic_rows::OBSERVER.set(observe_row);
        Some(case)
    })
    .as_ref()
}

#[derive(Default)]
struct Run {
    owner: Option<usize>,
    revision: u64,
    done: usize,
    source_sink_len: usize,
    flow: flow::Flow,
    costs: [(u64, u64, u64); 7],
    rows: std::collections::BTreeMap<u64, Location>,
    input: i64,
    commit: i64,
    failed: bool,
}
impl Case {
    // Opaque in-process owner token, never serialized.
    pub(super) fn complete(&self) -> bool {
        self.run
            .lock()
            .is_ok_and(|r| !r.failed && r.done == self.count && r.input == 0)
    }
    pub(super) fn incomplete_costs(&self, trace: &super::Trace) {
        if let Ok(r) = self.run.lock() {
            r.close_costs(trace);
        }
    }
    pub(super) fn partial(&self) -> Option<String> {
        let r = self.run.lock().ok()?;
        // A failed run may still locate a missing application or paint receipt.
        // Neither a partial edit nor any other data from this run enters statistics.
        Some(format!(
            "TEXZI_PERF3 {} incomplete {} {} {} {}\n",
            r.done + 1,
            u8::from(r.owner.is_some()),
            r.input,
            r.commit,
            u8::from(r.failed)
        ))
    }
    pub fn bind(&self, owner: usize, revision: u64) {
        let Ok(mut r) = self.run.lock() else { return };
        if r.owner.is_some() {
            r.failed = true;
            return;
        }
        r.owner = Some(owner);
        r.revision = revision;
    }
    pub fn invalidate(&self) {
        if let Ok(mut r) = self.run.lock()
            && r.done < self.count
        {
            r.failed = true;
        }
    }
    pub fn awaiting(&self, owner: usize) -> bool {
        self.run
            .lock()
            .is_ok_and(|r| r.owner == Some(owner) && r.input > 0 && !r.failed)
    }
    fn begin(&self, change: Option<(&str, &str)>, start: i64) -> bool {
        let Ok(mut r) = self.run.lock() else {
            return false;
        };
        let (before, after) = words(r.done);
        // Rich input can retain a suffix of the document word. Source
        // Backspace edits the document directly, leaving the sink intact.
        // Reconstruct that prefix solely from the prescribed insertions
        // since the last reset. Never keep any input characters.
        // A malformed change must never stand in for a Backspace key.
        let matches = match (change, after.strip_prefix(before)) {
            (None, None) => true,
            (Some((previous, current)), Some(expected)) => {
                let prefix_ok = if self.rich {
                    before.ends_with(previous)
                } else {
                    previous.is_empty() || source_prefix(previous, r.done, r.source_sink_len)
                };
                prefix_ok && current.strip_prefix(previous) == Some(expected)
            }
            _ => false,
        };
        if r.failed
            || r.owner.is_none()
            || r.done >= self.count
            || r.input != 0
            || start <= 0
            || !matches
        {
            r.failed = true;
            return false;
        }
        if !self.rich
            && let Some((_, current)) = change
        {
            r.source_sink_len = current.len();
        }
        r.rows.clear();
        r.input = start;
        true
    }
    pub fn committed(
        &self,
        owner: usize,
        previous: u64,
        revision: u64,
        from: usize,
        range: std::ops::Range<usize>,
        added: &str,
        to: usize,
        bytes: usize,
    ) {
        let now = tick();
        let Ok(mut r) = self.run.lock() else { return };
        let (old, new) = words(r.done);
        let caret = self.anchor + old.len();
        let next = self.anchor + new.len();
        if r.failed
            || r.owner != Some(owner)
            || r.revision != previous
            || previous.checked_add(1) != Some(revision)
            || r.input == 0
            || r.commit != 0
            || now < r.input
            || from != caret
            || to != next
            || range != (next.min(caret)..caret)
            || added != new.strip_prefix(old).unwrap_or("")
            || bytes != SIZE + new.len()
        {
            r.failed = true;
            return;
        }
        r.commit = now;
        if cost::RECORD.get().is_some() {
            r.flow = Default::default();
            r.costs = Default::default();
            cost::GENERATION.store(r.done + 1, std::sync::atomic::Ordering::Release);
        }
        r.revision = revision;
    }
}

fn note(seq: usize, phase: Phase, units: usize, elapsed: std::time::Duration) {
    if let Some(case) = active()
        && let Ok(mut r) = case.run.lock()
    {
        r.record(seq, phase, units, elapsed);
    }
}

impl Run {
    fn record(&mut self, seq: usize, phase: Phase, units: usize, elapsed: std::time::Duration) {
        if self.failed || self.done + 1 != seq || self.commit == 0 {
            return;
        }
        let (calls, amount, ns) = &mut self.costs[phase as usize];
        *calls += 1;
        *amount += units as u64;
        *ns = ns.saturating_add(elapsed.as_nanos() as u64);
    }
    fn close_costs(&self, trace: &super::Trace) {
        if cost::RECORD.get().is_none() || self.commit == 0 {
            return;
        }
        cost::GENERATION.store(0, std::sync::atomic::Ordering::Release);
        let mut line = format!("TEXZI_COST1 {} {}", self.done + 1, self.revision);
        for (calls, units, ns) in self.costs {
            use std::fmt::Write;
            let _ = write!(line, " {calls} {units} {ns}");
        }
        line.push('\n');
        trace.batch_line(&line);
    }
}

fn source_prefix(previous: &str, done: usize, retained: usize) -> bool {
    const INSERTS: &[u8] = b"XABCD";
    let cycle = done % WORDS.len();
    // X, Backspace, A, B, C, D, then four Backspaces.
    let total = done / WORDS.len() * INSERTS.len()
        + usize::from(cycle > 0)
        + cycle.saturating_sub(2).min(4);
    previous.len() == retained
        && retained <= total
        && previous
            .bytes()
            .rev()
            .enumerate()
            .all(|(i, b)| b == INSERTS[(total - 1 - i) % INSERTS.len()])
}

fn words(done: usize) -> (&'static str, &'static str) {
    (WORDS[done % 10], WORDS[(done + 1) % 10])
}

impl Case {
    // Rich text uses a whole block in model units. Source wraps are
    // validated independently against their absolute display-map range.
    fn column(&self, text: &str, word: &str) -> Option<u32> {
        if text.len() > SIZE + 16 || (!matches!(self.row, Row::Single(..)) && text.len() > 96) {
            return None;
        }
        let s = text.trim_matches('\u{200b}');
        let prefix = (text.len() - text.trim_start_matches('\u{200b}').len()) / 3;
        let col = match self.row {
            Row::Single(at, unit) => {
                if !matches!(s.len().checked_sub(word.len()), Some(1_180_000 | 1_179_998))
                    || s.get(at - 1..at) != Some("x")
                    || !s.get(at..)?.starts_with(word)
                    || s.get(at + word.len()..)?.as_bytes().first() != Some(&b'x')
                {
                    return None;
                }
                unit
            }
            Row::Paragraph(at) => {
                let base = "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx";
                if s != format!("{}{word}{}", &base[..at], &base[at..]) {
                    return None;
                }
                base[..at].encode_utf16().count()
            }
            Row::Table(i, at) => {
                let n = if i == 19999 { 27 } else { 28 };
                let xs = "x".repeat(n);
                let (base, offset) = if self.rich {
                    (format!("中文 bold {:02} {xs}", i % 100), at - 14)
                } else {
                    (format!("| {i:05} | 中文 **bold** {:02} {xs}|", i % 100), at)
                };
                if s != format!("{}{word}{}", base.get(..offset)?, base.get(offset..)?) {
                    return None;
                }
                base[..offset].encode_utf16().count()
            }
        };
        u32::try_from(prefix + col).ok()
    }
}

// The same text can appear in thousands of slots. Coordinates come from
// the display map or the selected model block after the Store receipt.
// Neither the native id nor these coordinates leave the process.
fn observe_row(id: u64, location: Option<Location>) {
    let Some(case) = active() else { return };
    let Ok(mut run) = case.run.lock() else { return };
    if run.failed || run.commit == 0 {
        return;
    }
    run.rows.remove(&id);
    if let Some(loc) = location.filter(|loc| case.address(*loc, run.done)) {
        run.rows.insert(id, loc);
    }
}

impl Case {
    fn address(&self, loc: Location, seq: usize) -> bool {
        let (from, to) = words(seq);
        match loc {
            Location::Source { start, end } => {
                let glyph = self.anchor + to.len() - usize::from(to.len() > from.len());
                !self.rich && start <= glyph && glyph < end && end <= SIZE + to.len()
            }
            Location::Rich { block, cell, caret } => {
                if !self.rich {
                    return false;
                }
                let (root, expected_cell, units) = match self.row {
                    Row::Paragraph(at) => (self.anchor / 59, None, at - 6),
                    Row::Single(_, unit) => (0, None, unit),
                    // Header precedes the data rows. The second cell strips
                    // the Markdown prefix and two pairs of emphasis marks.
                    Row::Table(i, at) => (0, Some((i + 1, 1)), at - 14 - 4),
                };
                (block, cell, caret) == (root, expected_cell, units + to.len())
            }
        }
    }

    fn glyph(&self, loc: Location, seq: usize, text: &str) -> Option<u32> {
        if !self.address(loc, seq) {
            return None;
        }
        let (from, to) = words(seq);
        let shift = to.len() - usize::from(to.len() > from.len());
        let Location::Source { start, end } = loc else {
            return self.column(text, to)?.checked_add(shift as u32);
        };
        // Compare exactly the expected byte slice, including fragments
        // starting inside the inserted word. Never search for a substring.
        if text.len() != end - start {
            return None;
        }
        let base = "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx";
        let table;
        let (line, offset, repeat) = match self.row {
            Row::Table(i, at) => {
                table = format!(
                    "| {i:05} | 中文 **bold** {:02} {}|",
                    i % 100,
                    "x".repeat(if i == 19999 { 27 } else { 28 })
                );
                (table.as_bytes(), self.anchor - at, false)
            }
            Row::Paragraph(at) => (base.as_bytes(), self.anchor - at, false),
            Row::Single(..) => (
                "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx  ".as_bytes(),
                0,
                true,
            ),
        };
        for (i, byte) in (start..end).zip(text.bytes()) {
            let expected = if (self.anchor..self.anchor + to.len()).contains(&i) {
                *to.as_bytes().get(i - self.anchor)?
            } else {
                let at = i.checked_sub(offset + if i >= self.anchor { to.len() } else { 0 })?;
                *line.get(if repeat { at % line.len() } else { at })?
            };
            if byte != expected {
                return None;
            }
        }
        u32::try_from(
            text.get(..self.anchor + shift - start)?
                .encode_utf16()
                .count(),
        )
        .ok()
    }
}

fn token(view: &NshView, rich: bool) -> Option<u64> {
    let state = view.try_state()?;
    let id = state.props.native_id.as_deref()?;
    let prefix = if rich {
        synthetic_rows::RICH_PREFIX
    } else {
        #[cfg(feature = "editor")]
        {
            nsh_base::editor::DOCUMENT_ROW_NATIVE_PREFIX
        }
        #[cfg(not(feature = "editor"))]
        {
            return None;
        }
    };
    id.strip_prefix(prefix)?.parse().ok()
}

#[derive(Default)]
pub(super) struct Observer {
    input: std::cell::RefCell<Option<Target>>,
    mounted: std::cell::RefCell<Vec<(WeakView, Option<std::rc::Rc<flow::Packet>>)>>,
    packet: std::cell::Cell<Option<std::rc::Rc<flow::Packet>>>,
}

#[derive(Clone)]
pub(super) struct Paint {
    row: WeakView,
    seq: usize,
    token: u64,
    location: Location,
    painted: bool,
    packet: Option<std::rc::Rc<flow::Packet>>,
    draw: Option<Box<flow::Draw>>,
}

impl Observer {
    pub(super) fn begin(&self, case: &Case, view: &NshView, change: Option<(&str, &str)>) {
        let start = tick();
        let Some((owner, rich)) = body_scope(view) else {
            case.invalidate();
            return;
        };
        let mut current = self.input.borrow_mut();
        if rich != case.rich
            || current.as_ref().is_some_and(|t| {
                t.input.upgrade().as_ref() != Some(view)
                    || t.owner.upgrade().as_ref() != Some(&owner)
            })
        {
            case.invalidate();
            return;
        }
        if case.begin(change, start) {
            *current = Some(Target {
                owner: owner.downgrade(),
                input: view.downgrade(),
            });
            self.mounted.borrow_mut().clear();
        }
    }

    // Text can precede both Insert and ViewProps in the same mount batch.
    // Resolve ancestry and native identity only at the real frame boundary.
    pub(super) fn frame(&self) -> Option<Paint> {
        let case = active()?;
        let input = self.input.borrow();
        let target = input.as_ref()?;
        let r = case.run.lock().ok()?;
        if r.failed || r.commit == 0 || r.rows.is_empty() {
            return None;
        }
        let mut found: Option<Paint> = None;
        for (weak, packet) in self.mounted.borrow().iter() {
            let Some(view) = weak.upgrade() else { continue };
            let Some(token) = token(&view, case.rich) else {
                continue;
            };
            let Some(&location) = r.rows.get(&token) else {
                continue;
            };
            if !target.matches(&view) || rich_document(&view) != case.rich {
                continue;
            }
            if found
                .as_ref()
                .is_some_and(|p| p.row.upgrade().as_ref() != Some(&view))
            {
                return None;
            }
            found = Some(Paint {
                row: view.downgrade(),
                seq: r.done,
                token,
                location,
                painted: false,
                packet: packet.clone(),
                draw: None,
            });
        }
        found
    }
}

impl Paint {
    pub(super) fn index(&self, view: &NshView, text: &str, document: bool) -> Option<u32> {
        if self.row.upgrade().as_ref() != Some(view) {
            return None;
        }
        let case = active()?;
        if case.rich != rich_document(view)
            || (!case.rich && !document)
            || token(view, case.rich) != Some(self.token)
        {
            return None;
        }
        case.glyph(self.location, self.seq, text)
    }
    pub(super) fn painted(&mut self) {
        self.painted = true
    }
}

impl super::Trace {
    pub(crate) fn observes_edits(&self) -> bool {
        self.edits.is_some()
    }
    pub(crate) fn backspace(&self, view: &NshView) {
        if let Some((case, observer)) = &self.edits
            && self.owns_input(view)
        {
            observer.begin(case, view, None);
        }
    }
    pub(crate) fn text_mounted(&self, view: &NshView) {
        if let Some((case, observer)) = &self.edits
            && observer.input.borrow().is_some()
            && case.run.lock().is_ok_and(|r| !r.failed && r.commit > 0)
        {
            let packet = observer.packet.take();
            observer
                .mounted
                .borrow_mut()
                .push((view.downgrade(), packet.clone()));
            observer.packet.set(packet);
        }
    }
    pub(super) fn finish_edit(&self, paint: Option<Paint>, end: i64) {
        let Some((case, observer)) = &self.edits else {
            return;
        };
        let Some(p) = paint.filter(|p| p.painted) else {
            return;
        };
        let Some(row) = p.row.upgrade() else { return };
        if !observer
            .input
            .borrow()
            .as_ref()
            .is_some_and(|t| t.matches(&row))
        {
            return;
        }
        let Ok(mut r) = case.run.lock() else { return };
        if r.rows.get(&p.token) != Some(&p.location)
            || !self.owns_input(&row)
            || r.failed
            || r.done != p.seq
            || r.commit == 0
            || r.commit > end
        {
            return;
        }
        let (old, new) = words(r.done);
        let (caret, next) = (case.anchor + old.len(), case.anchor + new.len());
        let line = format!(
            "TEXZI_PERF3 {} edit {} {} {} {} {} {} {} {} {}\n",
            r.done + 1,
            r.input,
            r.commit,
            end,
            r.revision - 1,
            r.revision,
            caret.min(next),
            caret,
            next,
            SIZE + new.len()
        );
        if case.rich && cost::RECORD.get().is_some() {
            self.batch_line(&r.flow.line(
                r.done,
                r.revision,
                p.packet.as_deref(),
                p.draw.as_deref(),
            ));
        }
        r.close_costs(self);
        self.batch_line(&line);
        r.done += 1;
        r.input = 0;
        r.commit = 0;
        observer.mounted.borrow_mut().clear();
    }
    pub(super) fn batch_line(&self, line: &str) {
        self.emitted.set(self.emitted.get() + 1);
        self.checksum
            .set(line.bytes().fold(self.checksum.get(), |h, b| {
                (h ^ u32::from(b)).wrapping_mul(16777619)
            }));
        if self
            .file
            .get()
            .is_none_or(|f| super::file_sink::write(f, line).is_err())
        {
            self.failed.set(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_totals_exclude_precommit_and_late_work() {
        let mut r = Run::default();
        let elapsed = std::time::Duration::from_nanos(27);
        r.record(1, Phase::Layout, 100, elapsed);
        r.commit = 1;
        r.record(1, Phase::Layout, 5, elapsed);
        r.record(1, Phase::Layout, 7, elapsed);
        r.done = 1;
        r.record(1, Phase::Layout, 100, elapsed);
        assert_eq!(r.costs[Phase::Layout as usize], (2, 12, 54));
        assert_eq!(r.costs[Phase::Record as usize], (0, 0, 0));
    }

    #[test]
    fn wrapped_source_requires_current_absolute_slice_and_actual_glyph() {
        let base = "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx  ";
        for position in ["first", "mid", "last"] {
            let case = parse(&format!("single-{position}-source-10"), PathBuf::new()).unwrap();
            let mut line = base.repeat(20000);
            let at = case.anchor;
            line.insert(at, 'X');
            let start = at - 1;
            let end = at + 2;
            let loc = Location::Source { start, end };
            assert_eq!(case.glyph(loc, 0, &line[start..end]), Some(1));
            assert_eq!(case.glyph(loc, 0, "Xxx"), None);
            assert_eq!(case.glyph(loc, 1, "xXx"), None);
            assert_eq!(
                case.glyph(
                    Location::Source {
                        start: at,
                        end: at + 1
                    },
                    0,
                    "X"
                ),
                Some(0)
            );
            assert_eq!(
                case.glyph(
                    Location::Source {
                        start: at + 59,
                        end: at + 60
                    },
                    0,
                    "X"
                ),
                None
            );
            assert_eq!(
                case.glyph(
                    Location::Source {
                        start: at - 1,
                        end: at
                    },
                    1,
                    "x"
                ),
                None
            );
            line.remove(at);
            assert_eq!(
                case.glyph(
                    Location::Source {
                        start: at,
                        end: at + 1
                    },
                    1,
                    &line[at..at + 1]
                ),
                Some(0)
            );
        }
    }

    #[test]
    fn fresh_virtual_rows_must_name_the_selected_block_or_exact_source_byte() {
        let last = parse("short-last-rich-10", PathBuf::new()).unwrap();
        let rich = |block, caret| Location::Rich {
            block,
            cell: None,
            caret,
        };
        let mut row = "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx".to_string();
        row.insert(56, 'X');
        assert_eq!(last.glyph(rich(19999, 51), 0, &row), Some(50));
        assert_eq!(last.glyph(rich(19998, 51), 0, &row), None);
        assert_eq!(last.glyph(rich(19999, 50), 0, &row), None);
        row.remove(56);
        assert_eq!(last.glyph(rich(19999, 50), 1, &row), Some(50));
        assert_eq!(last.glyph(rich(0, 50), 1, &row), None);
        let short = parse("short-mid-source-10", PathBuf::new()).unwrap();
        row.insert(56, 'X');
        assert_eq!(
            short.glyph(
                Location::Source {
                    start: 589941,
                    end: 589999
                },
                0,
                &row
            ),
            Some(50)
        );
        let table = parse("table-mid-source-10", PathBuf::new()).unwrap();
        assert_eq!(
            table.glyph(
                Location::Source {
                    start: 590003,
                    end: 590006
                },
                0,
                "xXx"
            ),
            Some(1)
        );
        let table = parse("table-mid-rich-10", PathBuf::new()).unwrap();
        let cell = |r| Location::Rich {
            block: 0,
            cell: Some((r, 1)),
            caret: 13,
        };
        let text = format!("中文 bold 99 xX{}", "x".repeat(27));
        assert_eq!(table.glyph(cell(10000), 0, &text), Some(12));
        assert_eq!(table.glyph(cell(9900), 0, &text), None);
    }

    #[test]
    fn anchors_are_shape_specific_and_partial_rows_do_not_qualify() {
        assert!(parse("short-first-rich-11", PathBuf::new()).is_none());
        assert!(parse("short-first-rich-10-extra", PathBuf::new()).is_none());
        let short = parse("short-first-source-200", PathBuf::new()).unwrap();
        let row = "中文 English 😀 | 0123456789 xXxxxxxxxxxxxxxxxxxxxxxxx";
        assert_eq!(short.column(row, "X"), Some(28));
        assert_eq!(short.column(&row.replace("xX", "Xx"), "X"), None);
        let table = parse("table-mid-rich-10", PathBuf::new()).unwrap();
        assert_eq!(
            table.column("中文 bold 99 xABxxxxxxxxxxxxxxxxxxxxxxxxxxx", "AB"),
            Some(12)
        );
        assert_eq!(
            table.column("中文 bold 98 xABxxxxxxxxxxxxxxxxxxxxxxxxxxx", "AB"),
            None
        );
        let single = parse("single-last-rich-200", PathBuf::new()).unwrap();
        assert_eq!(single.column(row, "X"), None);
        let mut large = "中文 English 😀 | 0123456789 xxxxxxxxxxxxxxxxxxxxxxxx  ".repeat(20000);
        large.insert(single.anchor, 'X');
        assert_eq!(single.column(&large, "X"), Some(1059997));
    }
    #[test]
    fn sequential_sink_changes_match_two_hundred_edits_before_paint() {
        use nsh_core::ViewKind;
        for (mode, scope) in [
            ("rich", "texzi.rich.focus-scope"),
            ("source", "texzi.editor.reading-column"),
        ] {
            let owner = NshView::new(2, ViewKind::View);
            owner.state_mut().props.test_id = Some(scope.into());
            let input = NshView::new(4, ViewKind::Input);
            input.insert_before(&owner, None);
            for reset in [1, 3, 200] {
                let case = parse(&format!("short-first-{mode}-200"), PathBuf::new()).unwrap();
                case.bind(5, 0);
                let observer = Observer::default();
                let mut sink = String::new();
                let mut caret: usize = 34;
                for (i, key) in ["X", "", "A", "B", "C", "D", "", "", "", ""]
                    .into_iter()
                    .cycle()
                    .take(200)
                    .enumerate()
                {
                    if i % reset == 0 {
                        sink.clear();
                    }
                    let next = if key.is_empty() {
                        observer.begin(&case, &input, None);
                        // Source handles Backspace as a document command. The
                        // input field can retain X and then report XA, even
                        // though the document contains only A at the anchor.
                        if mode == "rich" {
                            sink.clear();
                        }
                        caret - 1
                    } else {
                        let previous = sink.clone();
                        sink.push_str(key);
                        observer.begin(&case, &input, Some((&previous, &sink)));
                        caret + 1
                    };
                    assert!(case.awaiting(5), "{mode} reset={reset} step={i}");
                    case.committed(
                        5,
                        i as u64,
                        i as u64 + 1,
                        caret,
                        next.min(caret)..caret,
                        key,
                        next,
                        SIZE + next - 34,
                    );
                    caret = next;
                    let mut run = case.run.lock().unwrap();
                    assert!(!run.failed && run.commit != 0);
                    // Advance only the test fixture. No Present or latency is inferred.
                    run.done += 1;
                    run.input = 0;
                    run.commit = 0;
                }
            }
        }
    }

    #[test]
    fn source_after_backspace_requires_an_exact_append_and_independent_document_receipt() {
        for bad in 0..8 {
            let case = parse("short-first-source-10", PathBuf::new()).unwrap();
            case.bind(5, 0);
            for (i, change) in [Some(("", "X")), None].into_iter().enumerate() {
                assert!(case.begin(change, 1));
                if i == 0 {
                    case.committed(5, 0, 1, 34, 34..34, "X", 35, SIZE + 1);
                } else {
                    case.committed(5, 1, 2, 35, 34..35, "", 34, SIZE);
                }
                let mut run = case.run.lock().unwrap();
                assert!(!run.failed && run.commit > 0);
                run.done += 1;
                run.input = 0;
                run.commit = 0;
            }
            let change = match bad {
                0 => ("Y", "YA"),
                1 => ("X", "A"),
                2 => ("X", "XAA"),
                3 => ("X", "XB"),
                _ => ("X", "XA"),
            };
            if bad < 4 {
                assert!(!case.begin(Some(change), 1));
                continue;
            }
            assert!(case.begin(Some(change), 1));
            if bad == 4 {
                assert!(!case.begin(Some(change), 2));
                continue;
            }
            case.committed(
                5,
                2,
                3,
                34,
                if bad == 5 { 33..34 } else { 34..34 },
                if bad == 6 { "XA" } else { "A" },
                35,
                SIZE + 1,
            );
            let run = case.run.lock().unwrap();
            assert_eq!(run.failed, bad != 7);
            assert_eq!(run.commit != 0, bad == 7);
        }
    }

    #[test]
    fn fourth_edit_requires_one_b_after_a_in_both_editor_sinks() {
        for mode in ["rich", "source"] {
            let at = |done, retained| {
                let case = parse(&format!("short-first-{mode}-200"), PathBuf::new()).unwrap();
                case.bind(5, 7);
                case.run.lock().unwrap().done = done;
                case.run.lock().unwrap().source_sink_len = retained;
                case
            };
            for previous in ["A", ""] {
                let case = at(3, previous.len());
                assert!(case.begin(Some((previous, &format!("{previous}B"))), 1));
                case.committed(5, 7, 8, 35, 35..35, "B", 36, SIZE + 2);
                let run = case.run.lock().unwrap();
                assert!(!run.failed && run.commit != 0);
            }
            assert!(at(4, 1).begin(Some(("B", "BC")), 1));
            assert!(at(195, 3).begin(Some(("ABC", "ABCD")), 1));
            for change in [
                ("", "AB"),
                ("A", "AC"),
                ("A", "B"),
                ("Q", "QB"),
                ("A", "A"),
                ("A", ""),
            ] {
                assert!(!at(3, change.0.len()).begin(Some(change), 1));
            }
            assert!(!at(3, 1).begin(None, 1));
        }
    }

    #[test]
    fn changes_require_one_owner_folded_anchor_one_step_and_a_real_delete() {
        for bad in 0..6 {
            let case = parse("short-first-rich-10", PathBuf::new()).unwrap();
            case.bind(5, 7);
            assert!(case.begin(Some(("", "X")), 1));
            case.committed(
                if bad == 0 { 6 } else { 5 },
                7,
                if bad == 1 { 9 } else { 8 },
                if bad == 2 { 33 } else { 34 },
                if bad == 3 { 33..34 } else { 34..34 },
                if bad == 4 { "Y" } else { "X" },
                35,
                SIZE + 1,
            );
            let r = case.run.lock().unwrap();
            assert_eq!(r.failed, bad < 5);
            assert_eq!(r.commit != 0, bad == 5);
        }
        let case = parse("short-first-source-10", PathBuf::new()).unwrap();
        case.bind(5, 7);
        case.run.lock().unwrap().done = 1;
        assert!(!case.begin(Some(("X", "")), 1));
        let case = parse("short-first-source-10", PathBuf::new()).unwrap();
        case.bind(5, 7);
        case.run.lock().unwrap().done = 1;
        assert!(case.begin(None, 1));
        case.committed(5, 7, 8, 35, 34..35, "", 34, SIZE);
        assert!(!case.complete());
        assert!(!case.begin(Some(("", "A")), 2));
    }
}
