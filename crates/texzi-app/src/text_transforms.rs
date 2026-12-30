//! Read-only previews of single-document transformations. Commit the prepared
//! Store change only after the UI revalidates the document, revision and view.

use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::HashSet,
    fmt,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
};
use texzi_document::{Body, BulkPart, PreparedBulk, PreparedBulkBuilder, Snapshot};
use texzi_search::{
    Options, Scope as SearchScope,
    pcre::{Budget, Piece, RegexError, RegexQuery, RegexSubject, VisitError},
};
use unicode_segmentation::UnicodeSegmentation;

const MAX_PREVIEW_ROWS: usize = 2_000;
// A UTF-8 scalar prefix limits each side to under 1 KiB, including ellipsis.
const PREVIEW_CHARS_PER_CELL: usize = 240;
const MAX_PREVIEW_TEXT_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    Document,
    Selection(Vec<Range<usize>>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SortOptions {
    pub descending: bool,
    pub ignore_case: bool,
    pub natural: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DedupOptions {
    pub ignore_surrounding_whitespace: bool,
    pub adjacent_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WhitespaceOperation {
    RemoveBlankLines,
    CollapseBlankLines,
    TrimLineEnd,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RegexOptions {
    pub pattern: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Format(formatter::Format),
    Sort(SortOptions),
    Deduplicate(DedupOptions),
    Whitespace(WhitespaceOperation),
    Regex(RegexOptions),
    Compose(Compose),
}

impl Operation {
    /// These rewrite the selected characters. The others cover whole lines.
    pub(crate) fn exact(&self) -> bool {
        match self {
            Self::Regex(_) => true,
            Self::Compose(compose) => compose.exact(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    pub affected_lines: usize,
    pub deleted_lines: usize,
    /// All regex matches, including matches whose replacement is identical.
    pub matches: u64,
    pub replacements: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub line: usize,
    pub last_line: usize,
    pub before: String,
    /// `None` means the entire source line was removed.
    pub after: Option<String>,
    pub hidden_changes: bool,
}

pub(crate) struct Preview {
    pub ranges: Vec<Range<usize>>,
    pub stats: Stats,
    pub rows: Vec<Row>,
    pub rows_truncated: bool,
    pub prepared: Option<PreparedBulk>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Format(&'static str, usize, usize),
    FormatLimit,
    /// The matches touch more separate places than one plan may hold.
    PlanLimit,
    EmptySelection,
    InvalidSelection,
    EmptyPattern,
    EmptySeparator,
    Regex(RegexError),
    Document(texzi_document::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(name, line, column) => f.write_str(&crate::i18n::format(
                "transform.formatError",
                &[("format", name), ("line", line), ("column", column)],
            )),
            Self::FormatLimit => f.write_str(crate::i18n::text("transform.formatLimit")),
            Self::PlanLimit => f.write_str(crate::i18n::text("transform.planLimit")),
            Self::EmptySelection => f.write_str(crate::i18n::text("transform.empty")),
            Self::InvalidSelection => f.write_str(crate::i18n::text("transform.invalidSelection")),
            Self::EmptyPattern => f.write_str(crate::i18n::text("transform.emptyPattern")),
            Self::EmptySeparator => f.write_str(crate::i18n::text("transform.emptySeparator")),
            Self::Regex(error) => error.fmt(f),
            Self::Document(texzi_document::Error::Cancelled) => {
                f.write_str(crate::i18n::text("transform.cancel"))
            }
            Self::Document(error) => f.write_str(&crate::i18n::format(
                "transform.error",
                &[("error", &format!("{error:?}"))],
            )),
        }
    }
}

impl From<texzi_document::Error> for Error {
    fn from(error: texzi_document::Error) -> Self {
        Self::Document(error)
    }
}

/// Line operations include all logical LF-delimited lines touched by each
/// nonempty selection. Regex uses the original byte ranges, including edges.
pub(crate) fn resolved_ranges(
    snapshot: &Snapshot,
    scope: &Scope,
    operation: &Operation,
) -> Result<Vec<Range<usize>>, Error> {
    let body = &snapshot.body;
    let Scope::Selection(selections) = scope else {
        return Ok(std::iter::once(0..body.len_bytes()).collect());
    };
    let canonical = SearchScope::selections(selections.iter().cloned());
    let spans = canonical.ranges().expect("selection scope");
    if selections.iter().any(|r| {
        body.source()
            .get_byte_slice(r.start.min(r.end)..r.start.max(r.end))
            .is_none()
    }) {
        return Err(Error::InvalidSelection);
    }
    if matches!(operation, Operation::Compose(Compose::Insert(_))) {
        // Carets are targets too, so keep the empty ranges the scope drops.
        return Ok(selections.clone());
    }
    if spans.is_empty() {
        return Err(Error::EmptySelection);
    }
    if matches!(operation, Operation::Compose(Compose::Wrap { .. })) {
        // Touching selections are wrapped one by one, so they must not merge.
        let mut ranges: Vec<_> = selections
            .iter()
            .filter(|r| !r.is_empty())
            .cloned()
            .collect();
        ranges.sort_by_key(|range| range.start);
        return Ok(ranges);
    }
    if operation.exact() {
        return Ok(spans.to_vec());
    }
    let mut result: Vec<Range<usize>> = Vec::with_capacity(spans.len());
    for span in spans {
        let first = line_at(body, span.start);
        let last = line_at(body, span.end - 1);
        let range = line_bytes(body, first).start..line_bytes(body, last).end;
        if let Some(previous) = result.last_mut().filter(|r| r.end > range.start) {
            previous.end = previous.end.max(range.end);
        } else {
            result.push(range);
        }
    }
    Ok(result)
}

/// Blocking work for an immutable snapshot. No changes are submitted to Store.
pub(crate) fn preview(
    snapshot: Snapshot,
    scope: Scope,
    operation: Operation,
    preview_limit: usize,
    cancel: Arc<AtomicBool>,
) -> Result<Preview, Error> {
    check(&cancel)?;
    let ranges = resolved_ranges(&snapshot, &scope, &operation)?;
    let mut plan = Plan::new(snapshot, preview_limit, cancel);
    if let Operation::Format(format) = operation {
        if !matches!(scope, Scope::Document) {
            return Err(Error::InvalidSelection);
        }
        plan.format_document(format)?;
    } else if let Operation::Regex(options) = operation {
        plan.regex(&scope, &ranges, &options)?;
    } else if let Operation::Compose(compose) = operation {
        plan.compose(&ranges, &compose)?;
    } else {
        for range in ranges.iter().filter(|range| !range.is_empty()) {
            match operation {
                Operation::Sort(options) => plan.sort(range, options)?,
                Operation::Deduplicate(options) => plan.deduplicate(range, options)?,
                Operation::Whitespace(options) => plan.whitespace(range, options)?,
                Operation::Regex(_) | Operation::Format(_) | Operation::Compose(_) => {
                    unreachable!()
                }
            }
        }
    }
    plan.finish(ranges)
}

struct Plan {
    body: Arc<Body>,
    cancel: Arc<AtomicBool>,
    builder: PreparedBulkBuilder,
    preview_limit: usize,
    preview_bytes: usize,
    stats: Stats,
    rows: Vec<Row>,
    rows_truncated: bool,
    last_affected_end: usize,
    regex_row: Option<RegexPreviewRow>,
    regex_joined_eof: bool,
}

struct RegexPreviewRow {
    line: usize,
    last: usize,
    start: usize,
    end: usize,
    cursor: usize,
    after: Snippet,
    hidden_changes: bool,
}

impl Plan {
    fn new(snapshot: Snapshot, preview_limit: usize, cancel: Arc<AtomicBool>) -> Self {
        let body = snapshot.body.clone();
        let builder = PreparedBulkBuilder::new(snapshot, cancel.clone());
        Self {
            body,
            cancel,
            builder,
            preview_limit: preview_limit.min(MAX_PREVIEW_ROWS),
            preview_bytes: 0,
            stats: Stats::default(),
            rows: Vec::new(),
            rows_truncated: false,
            last_affected_end: 0,
            regex_row: None,
            regex_joined_eof: false,
        }
    }

    fn finish(mut self, ranges: Vec<Range<usize>>) -> Result<Preview, Error> {
        check(&self.cancel)?;
        self.finish_regex_row();
        let prepared = if self.stats.affected_lines > 0 {
            Some(self.builder.finish()?).filter(PreparedBulk::has_changes)
        } else {
            None
        };
        if prepared.is_none() {
            return Ok(Preview {
                ranges,
                stats: Stats {
                    matches: self.stats.matches,
                    ..Stats::default()
                },
                rows: Vec::new(),
                rows_truncated: false,
                prepared,
            });
        }
        Ok(Preview {
            ranges,
            stats: self.stats,
            rows: self.rows,
            rows_truncated: self.rows_truncated,
            prepared,
        })
    }

    fn affected(&mut self, line: usize, last: usize) {
        let end = last + 1;
        self.stats.affected_lines += end.saturating_sub(line.max(self.last_affected_end));
        self.last_affected_end = self.last_affected_end.max(end);
    }

    fn push_preview(&mut self, row: Row) {
        let bytes = row.before.len() + row.after.as_ref().map_or(0, String::len);
        if self.preview_bytes + bytes > MAX_PREVIEW_TEXT_BYTES {
            self.rows_truncated = true;
            return;
        }
        self.preview_bytes += bytes;
        self.rows.push(row);
    }

    fn row(
        &mut self,
        line: usize,
        before: Range<usize>,
        after: Option<&[BulkPart<'_>]>,
        last: usize,
    ) {
        self.affected(line, last);
        if self.rows_truncated || self.rows.len() == self.preview_limit {
            self.rows_truncated = true;
            return;
        }
        let mut before_sample = Snippet::default();
        before_sample.append(self.body.source().byte_slice(before).chars());
        let mut cropped = before_sample.clipped();
        let before = before_sample.finish();
        let after = after.map(|parts| {
            let mut after_sample = Snippet::default();
            after_sample.append(parts.iter().flat_map(|part| text_chars(&self.body, part)));
            cropped |= after_sample.clipped();
            after_sample.finish()
        });
        let hidden_changes = cropped && after.as_ref() == Some(&before);
        self.push_preview(Row {
            line: line + 1,
            last_line: last + 1,
            before,
            after,
            hidden_changes,
        });
    }

    fn finish_regex_row(&mut self) {
        let Some(mut row) = self.regex_row.take() else {
            return;
        };
        let body = self.body.source();
        row.after
            .append(body.byte_slice(row.cursor..row.end).chars());
        let before = make_snippet(body.byte_slice(row.start..row.end).chars());
        let cropped = row.after.clipped();
        let after = row.after.finish();
        let hidden_changes = row.hidden_changes || (cropped && before == after);
        self.push_preview(Row {
            line: row.line + 1,
            last_line: row.last + 1,
            before,
            after: Some(after),
            hidden_changes,
        });
    }

    fn preview_replacement(&mut self, range: &Range<usize>, parts: &[BulkPart<'_>]) {
        // A consumed LF joins the next original row only when the replacement
        // leaves the boundary open. Captured and literal terminators both keep
        // the following row separate from this change.
        let at_eof = range.end == self.body.len_bytes();
        let ends_on_lf = !range.is_empty() && self.body.source().byte(range.end - 1) == b'\n';
        let terminal_lf_preserved = ends_on_lf && replacement_ends_in_lf(&self.body, parts);
        let joined_insertion = at_eof && range.is_empty() && self.regex_joined_eof;
        let first_offset = if joined_insertion {
            range.start - 1
        } else {
            range.start
        };
        let line = line_at(&self.body, first_offset);
        let last_offset =
            if joined_insertion || (!range.is_empty() && (at_eof || terminal_lf_preserved)) {
                range.end - 1
            } else {
                range.end
            };
        if at_eof && !range.is_empty() {
            self.regex_joined_eof = ends_on_lf && !terminal_lf_preserved;
        }
        let last = line_at(&self.body, last_offset);
        self.affected(line, last);
        if self.regex_row.as_ref().is_some_and(|row| line > row.last) {
            self.finish_regex_row();
        }
        if self.rows_truncated || self.rows.len() == self.preview_limit {
            self.rows_truncated = true;
            return;
        }
        let body = &self.body;
        let end = line_text(body, last).end.max(range.end);
        let row = self.regex_row.get_or_insert_with(|| {
            let start = line_text(body, line).start;
            RegexPreviewRow {
                line,
                last,
                start,
                end,
                cursor: start,
                after: Snippet::default(),
                hidden_changes: false,
            }
        });
        row.last = row.last.max(last);
        row.end = row.end.max(end);
        row.after
            .append(body.source().byte_slice(row.cursor..range.start).chars());
        row.hidden_changes |= row.after.full();
        row.after
            .append(parts.iter().flat_map(|part| text_chars(body, part)));
        row.cursor = range.end;
    }

    fn sort(&mut self, range: &Range<usize>, options: SortOptions) -> Result<(), Error> {
        let body = self.body.clone();
        let lines = covered_lines(&body, range);
        let mut ordered = Vec::with_capacity(lines.len());
        for index in lines.clone() {
            check(&self.cancel)?;
            let content = line_text(&body, index);
            let text = contents(&body, content.clone());
            let key = if options.ignore_case {
                Cow::Owned(text.to_lowercase())
            } else {
                text
            };
            ordered.push((content, key));
        }
        // Stable sorting preserves the original order of tied rows in both directions.
        ordered.sort_by(|(_, a), (_, b)| {
            let comparison = if options.natural {
                natural_cmp(a, b)
            } else {
                a.cmp(b)
            };
            if options.descending {
                comparison.reverse()
            } else {
                comparison
            }
        });
        check(&self.cancel)?;
        for (index, (origin, _)) in lines.zip(ordered) {
            let old = line_text(&body, index);
            if old == origin
                || body.source().byte_slice(old.clone()) == body.source().byte_slice(origin.clone())
            {
                continue;
            }
            // Keep separators at their original positions, including mixed EOL
            // and the missing terminal separator of an unterminated document.
            let parts = [BulkPart::Original(origin)];
            self.row(index, old.clone(), Some(&parts), index);
            self.builder.replace(old, parts)?;
        }
        Ok(())
    }

    fn deduplicate(&mut self, range: &Range<usize>, options: DedupOptions) -> Result<(), Error> {
        let body = self.body.clone();
        let mut previous = None;
        let mut seen = HashSet::new();
        self.delete_lines(range, |_, line| {
            let text = contents(&body, line);
            let key = if options.ignore_surrounding_whitespace {
                match text {
                    Cow::Borrowed(s) => Cow::Borrowed(s.trim()),
                    Cow::Owned(s) => Cow::Owned(s.trim().to_owned()),
                }
            } else {
                text
            };
            if options.adjacent_only {
                let duplicate = previous.as_ref() == Some(&key);
                previous = Some(key);
                duplicate
            } else {
                !seen.insert(key)
            }
        })
    }

    fn whitespace(
        &mut self,
        range: &Range<usize>,
        operation: WhitespaceOperation,
    ) -> Result<(), Error> {
        let body = self.body.clone();
        if operation == WhitespaceOperation::TrimLineEnd {
            for index in covered_lines(&body, range) {
                check(&self.cancel)?;
                let content = line_text(&body, index);
                let len = contents(&body, content.clone())
                    .trim_end_matches(horizontal_space)
                    .len();
                let trimmed = content.start..content.start + len;
                if trimmed.end != content.end {
                    let parts = [BulkPart::Original(trimmed.clone())];
                    self.row(index, content.clone(), Some(&parts), index);
                    self.builder.replace(trimmed.end..content.end, [])?;
                }
            }
            return Ok(());
        }
        let mut previous_blank = false;
        self.delete_lines(range, |_, line| {
            let blank = body.source().byte_slice(line).chars().all(horizontal_space);
            let in_run = std::mem::replace(&mut previous_blank, blank);
            blank && (operation == WhitespaceOperation::RemoveBlankLines || in_run)
        })
    }

    fn delete_lines(
        &mut self,
        scope: &Range<usize>,
        mut delete: impl FnMut(usize, Range<usize>) -> bool,
    ) -> Result<(), Error> {
        let body = self.body.clone();
        let mut pending: Option<Range<usize>> = None;
        let mut last_terminated = true;
        for index in covered_lines(&body, scope) {
            check(&self.cancel)?;
            let full = line_bytes(&body, index);
            let content = line_text(&body, index);
            if delete(index, content.clone()) {
                self.row(index, content.clone(), None, index);
                self.stats.deleted_lines += 1;
                last_terminated = content.end < full.end;
                pending.get_or_insert_with(|| full.clone()).end = full.end;
            } else if let Some(run) = pending.take() {
                self.builder.replace(run, [])?;
            }
        }
        if let Some(mut run) = pending {
            if !last_terminated && run.start > scope.start {
                // Preserve an unterminated ending when the prior separator is
                // within this scope. Never consume a separator outside it.
                run.start -= 1;
            }
            self.builder.replace(run, [])?;
        }
        Ok(())
    }

    fn regex(
        &mut self,
        scope: &Scope,
        ranges: &[Range<usize>],
        options: &RegexOptions,
    ) -> Result<(), Error> {
        if options.pattern.is_empty() {
            return Err(Error::EmptyPattern);
        }
        let scope = match scope {
            Scope::Document => SearchScope::Document,
            Scope::Selection(_) => SearchScope::selections(ranges.iter().cloned()),
        };
        let cancel = self.cancel.clone();
        let budget = Budget::new(&cancel);
        let subject = RegexSubject::stage(self.body.source(), &budget).map_err(Error::Regex)?;
        let query = RegexQuery {
            pattern: &options.pattern,
            options: Options {
                case_sensitive: options.case_sensitive,
                whole_word: options.whole_word,
            },
            scope: &scope,
        };
        self.stats.matches = subject
            .replacements(
                query,
                &options.replacement,
                None,
                &budget,
                |range, replacement| {
                    self.plan_replacement(
                        range,
                        replacement.pieces().map(|piece| match piece {
                            Piece::Text(text) => BulkPart::Literal(text),
                            Piece::Source(range) => BulkPart::Original(range),
                        }),
                    )
                },
            )
            .map_err(|error| match error {
                VisitError::Search(error) => Error::Regex(error),
                VisitError::Visitor(error) => error,
            })?;
        Ok(())
    }

    fn plan_replacement<'a>(
        &mut self,
        range: Range<usize>,
        parts: impl IntoIterator<Item = BulkPart<'a>>,
    ) -> Result<(), Error> {
        let parts: Vec<_> = parts.into_iter().collect();
        let mut original = self.body.source().byte_slice(range.clone()).chars();
        let mut same = true;
        for part in &parts {
            for (i, ch) in text_chars(&self.body, part).enumerate() {
                if i.is_multiple_of(4096) {
                    check(&self.cancel)?;
                }
                if original.next() != Some(ch) {
                    same = false;
                    break;
                }
            }
            if !same {
                break;
            }
        }
        if same && original.next().is_none() {
            // Identical text leaves original EOL metadata and disk aliases intact.
            return Ok(());
        }
        self.preview_replacement(&range, &parts);
        self.stats.replacements += 1;
        self.builder.replace(range, parts)?;
        Ok(())
    }
}

fn check(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(AtomicOrdering::Acquire) {
        Err(texzi_document::Error::Cancelled.into())
    } else {
        Ok(())
    }
}

fn line_at(body: &Body, offset: usize) -> usize {
    let (mut first, mut past) = (0, body.logical_line_count());
    while first + 1 < past {
        let mid = first + (past - first) / 2;
        if line_bytes(body, mid).start <= offset {
            first = mid;
        } else {
            past = mid;
        }
    }
    first
}

fn line_bytes(body: &Body, index: usize) -> Range<usize> {
    body.logical_line_bytes(index)
        .expect("logical line in body")
}

fn line_text(body: &Body, index: usize) -> Range<usize> {
    let mut range = line_bytes(body, index);
    if !range.is_empty() && body.source().byte(range.end - 1) == b'\n' {
        range.end -= 1;
    }
    range
}

fn covered_lines(body: &Body, range: &Range<usize>) -> Range<usize> {
    line_at(body, range.start)..line_at(body, range.end - 1) + 1
}

fn contents(body: &Body, range: Range<usize>) -> Cow<'_, str> {
    let slice = body.source().byte_slice(range);
    match slice.as_str() {
        Some(text) => Cow::Borrowed(text),
        None => Cow::Owned(slice.to_string()),
    }
}

fn horizontal_space(ch: char) -> bool {
    ch.is_whitespace()
        && !matches!(
            ch,
            '\r' | '\n' | '\x0b' | '\x0c' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
}

#[derive(Default)]
struct Snippet {
    text: String,
    chars: usize,
}

impl Snippet {
    fn full(&self) -> bool {
        self.chars >= PREVIEW_CHARS_PER_CELL
    }

    fn clipped(&self) -> bool {
        self.chars > PREVIEW_CHARS_PER_CELL
    }

    fn append(&mut self, chars: impl Iterator<Item = char>) {
        if self.clipped() {
            return;
        }
        for ch in chars.take(PREVIEW_CHARS_PER_CELL - self.chars + 1) {
            self.text.push(ch);
            self.chars += 1;
        }
    }

    fn finish(mut self) -> String {
        if self.clipped() {
            // Keep the first omitted scalar as lookahead. If it belongs to
            // the preceding grapheme, omit that whole grapheme too.
            let end = self.text.grapheme_indices(true).next_back().unwrap().0;
            self.text.truncate(end);
            self.text.push('…');
        }
        self.text
    }
}

fn make_snippet(chars: impl Iterator<Item = char>) -> String {
    let mut snippet = Snippet::default();
    snippet.append(chars);
    snippet.finish()
}

fn normalized_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || match chars.next()? {
        '\r' => {
            chars.next_if_eq(&'\n');
            Some('\n')
        }
        ch => Some(ch),
    })
}

fn text_chars<'a>(body: &'a Body, part: &'a BulkPart<'_>) -> impl Iterator<Item = char> + 'a {
    let (source, literal) = match part {
        BulkPart::Literal(text) => (None, Some(*text)),
        BulkPart::Original(range) => (Some(body.source().byte_slice(range.clone())), None),
    };
    source
        .into_iter()
        .flat_map(|slice| slice.chars())
        .chain(literal.into_iter().flat_map(normalized_chars))
}

fn replacement_ends_in_lf(body: &Body, parts: &[BulkPart<'_>]) -> bool {
    parts
        .iter()
        .rev()
        .find_map(|part| match part {
            BulkPart::Original(range) => {
                (!range.is_empty()).then(|| body.source().byte(range.end - 1))
            }
            BulkPart::Literal(text) => text.as_bytes().last().copied(),
        })
        .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
}

fn natural_cmp(mut a: &str, mut b: &str) -> Ordering {
    while let (Some(left), Some(right)) = (a.chars().next(), b.chars().next()) {
        if left.is_ascii_digit() && right.is_ascii_digit() {
            let width = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
            let (a_part, a_rest) = a.split_at(width(a));
            let (b_part, b_rest) = b.split_at(width(b));
            let (a_digits, b_digits) = (
                a_part.trim_start_matches('0'),
                b_part.trim_start_matches('0'),
            );
            let order = a_digits
                .len()
                .cmp(&b_digits.len())
                .then_with(|| a_digits.cmp(b_digits));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (a_rest, b_rest);
        } else {
            let order = left.cmp(&right);
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (&a[left.len_utf8()..], &b[right.len_utf8()..]);
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests;

mod compose;
pub(crate) mod formatter;
pub(crate) use compose::{Case, Compose, Extract, Filter, Normal, Number, SortItems, convert_case};
