//! Toolbox transformations. Each edit replaces only the characters that
//! change, so untouched line separators keep their own EOL and provenance.
use super::*;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use std::ops::ControlFlow;
use texzi_search::Literal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Case {
    Upper,
    Lower,
    Title,
    Snake,
    Camel,
    Pascal,
    Kebab,
    UpperSnake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Normal {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filter {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    /// Remove the matching lines instead of keeping only them.
    pub drop: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Extract {
    pub pattern: String,
    pub template: String,
    pub case_sensitive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Number {
    pub start: i64,
    pub step: i64,
    pub digits: usize,
    pub separator: String,
    pub skip_blank: bool,
    /// Drop a number that already starts the line.
    pub strip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SortItems {
    pub separator: String,
    pub descending: bool,
    pub ignore_case: bool,
    pub dedupe: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Compose {
    Reverse,
    Filter(Filter),
    TrimChars {
        /// An empty set stands for whitespace.
        chars: String,
        start: bool,
        end: bool,
    },
    Tabs {
        to_spaces: bool,
        width: usize,
    },
    Affix {
        prefix: String,
        suffix: String,
        remove: bool,
        skip_blank: bool,
    },
    Number(Number),
    Column {
        /// One-based grapheme column.
        column: usize,
        replace: usize,
        text: String,
        pad: bool,
    },
    Extract(Extract),
    Join {
        separator: String,
        trim: bool,
    },
    Reflow {
        width: usize,
    },
    Split {
        separator: String,
        trim: bool,
    },
    SortItems(SortItems),
    Width {
        to_half: bool,
    },
    Punctuation {
        to_chinese: bool,
    },
    Unicode(Normal),
    Wrap {
        before: String,
        after: String,
    },
    /// Replaces every selection and fills every caret.
    Insert(String),
}

impl Compose {
    pub(super) fn exact(&self) -> bool {
        matches!(
            self,
            Self::Split { .. }
                | Self::SortItems(_)
                | Self::Width { .. }
                | Self::Punctuation { .. }
                | Self::Unicode(_)
                | Self::Wrap { .. }
                | Self::Insert(_)
        )
    }
}

impl Plan {
    pub(super) fn compose(
        &mut self,
        ranges: &[Range<usize>],
        compose: &Compose,
    ) -> Result<(), Error> {
        match compose {
            Compose::Filter(options) => return self.filter(ranges, options),
            Compose::Extract(options) => return self.extract(ranges, options),
            Compose::Join { separator, trim } => {
                // Several carets on neighboring lines describe one block.
                let mut blocks: Vec<Range<usize>> = Vec::new();
                for range in ranges {
                    match blocks.last_mut().filter(|last| last.end >= range.start) {
                        Some(last) => last.end = range.end,
                        None => blocks.push(range.clone()),
                    }
                }
                for block in blocks.iter().filter(|block| !block.is_empty()) {
                    self.join(block, separator, *trim)?;
                }
                return Ok(());
            }
            Compose::Insert(text) => {
                for range in ranges {
                    self.plan_replacement(range.clone(), [BulkPart::Literal(text)])?;
                }
                return Ok(());
            }
            _ => {}
        }
        let mut number = 0;
        for range in ranges.iter().filter(|range| !range.is_empty()) {
            match compose {
                Compose::Reverse => self.reverse(range)?,
                Compose::TrimChars { chars, start, end } => {
                    self.each_line(range, |plan, line| {
                        let text = contents(&plan.body, line.clone()).into_owned();
                        let trimmed = |ch: char| {
                            if chars.is_empty() {
                                horizontal_space(ch)
                            } else {
                                chars.contains(ch)
                            }
                        };
                        let mut kept = text.as_str();
                        if *start {
                            kept = kept.trim_start_matches(trimmed);
                        }
                        let from = line.start + text.len() - kept.len();
                        if *end {
                            kept = kept.trim_end_matches(trimmed);
                        }
                        let part = BulkPart::Original(from..from + kept.len());
                        plan.plan_replacement(line, [part])
                    })?
                }
                Compose::Tabs { to_spaces, width } => {
                    self.each_line(range, |plan, line| plan.tabs(line, *to_spaces, *width))?
                }
                Compose::Affix {
                    prefix,
                    suffix,
                    remove,
                    skip_blank,
                } => self.each_line(range, |plan, line| {
                    let text = contents(&plan.body, line.clone()).into_owned();
                    if *skip_blank && text.chars().all(horizontal_space) {
                        return Ok(());
                    }
                    if *remove {
                        let kept = text.strip_prefix(prefix.as_str()).unwrap_or(&text);
                        let from = line.start + text.len() - kept.len();
                        let kept = kept.strip_suffix(suffix.as_str()).unwrap_or(kept);
                        let part = BulkPart::Original(from..from + kept.len());
                        return plan.plan_replacement(line, [part]);
                    }
                    plan.surround(line, prefix, suffix)
                })?,
                Compose::Number(options) => self.each_line(range, |plan, line| {
                    let text = contents(&plan.body, line.clone()).into_owned();
                    if options.skip_blank && text.chars().all(horizontal_space) {
                        return Ok(());
                    }
                    let value = options
                        .start
                        .saturating_add(options.step.saturating_mul(number));
                    number += 1;
                    let sign = if value < 0 { "-" } else { "" };
                    let label = format!(
                        "{sign}{:0>1$}{2}",
                        value.unsigned_abs(),
                        options.digits,
                        options.separator
                    );
                    let old = if options.strip {
                        numbering(&text, &label, &options.separator)
                    } else {
                        0
                    };
                    let kept = BulkPart::Original(line.start + old..line.end);
                    plan.plan_replacement(line, [BulkPart::Literal(&label), kept])
                })?,
                Compose::Column {
                    column,
                    replace,
                    text,
                    pad,
                } => self.each_line(range, |plan, line| {
                    plan.column(line, *column, *replace, text, *pad)
                })?,
                Compose::Reflow { width } => self.reflow(range, *width)?,
                Compose::Split { separator, trim } => self.split(range, separator, *trim)?,
                Compose::SortItems(options) => self.sort_items(range, options)?,
                Compose::Width { to_half } => self.map_text(range, |text| {
                    text.chars().map(|ch| convert_width(ch, *to_half)).collect()
                })?,
                Compose::Punctuation { to_chinese } => self
                    .map_text_in_context(range, |line, at| {
                        convert_punctuation(line, at, *to_chinese)
                    })?,
                Compose::Unicode(form) => self.map_text(range, |text| normalize(text, *form))?,
                Compose::Wrap { before, after } => self.surround(range.clone(), before, after)?,
                Compose::Filter(_)
                | Compose::Extract(_)
                | Compose::Join { .. }
                | Compose::Insert(_) => unreachable!("handled across all ranges"),
            }
        }
        Ok(())
    }

    fn each_line(
        &mut self,
        range: &Range<usize>,
        mut edit: impl FnMut(&mut Self, Range<usize>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for index in covered_lines(&self.body, range) {
            check(&self.cancel)?;
            let line = line_text(&self.body, index);
            edit(self, line)?;
        }
        Ok(())
    }

    fn surround(&mut self, range: Range<usize>, before: &str, after: &str) -> Result<(), Error> {
        let parts = [
            BulkPart::Literal(before),
            BulkPart::Original(range.clone()),
            BulkPart::Literal(after),
        ];
        self.plan_replacement(range, parts)
    }

    /// Rewrites the part of each physical line inside the exact range.
    fn map_text(
        &mut self,
        range: &Range<usize>,
        map: impl Fn(&str) -> String,
    ) -> Result<(), Error> {
        self.map_text_in_context(range, |line, at| map(&line[at]))
    }

    fn map_text_in_context(
        &mut self,
        range: &Range<usize>,
        map: impl Fn(&str, Range<usize>) -> String,
    ) -> Result<(), Error> {
        self.each_line(range, |plan, line| {
            let at = line.start.max(range.start)..line.end.min(range.end);
            if at.is_empty() {
                return Ok(());
            }
            let text = contents(&plan.body, line.clone()).into_owned();
            let changed = map(&text, at.start - line.start..at.end - line.start);
            plan.plan_replacement(at, [BulkPart::Literal(&changed)])
        })
    }

    fn reverse(&mut self, range: &Range<usize>) -> Result<(), Error> {
        let body = self.body.clone();
        let lines = covered_lines(&body, range);
        for (index, origin) in lines.clone().zip(lines.rev()) {
            check(&self.cancel)?;
            let part = BulkPart::Original(line_text(&body, origin));
            self.plan_replacement(line_text(&body, index), [part])?;
        }
        Ok(())
    }

    fn tabs(&mut self, line: Range<usize>, to_spaces: bool, width: usize) -> Result<(), Error> {
        let width = width.max(1);
        let text = contents(&self.body, line.clone()).into_owned();
        let mut column = 0;
        if to_spaces {
            for (at, ch) in text.char_indices() {
                if ch != '\t' {
                    column += display_width(ch);
                    continue;
                }
                let spaces = width - column % width;
                column += spaces;
                let at = line.start + at;
                let fill = " ".repeat(spaces);
                self.plan_replacement(at..at + 1, [BulkPart::Literal(&fill)])?;
            }
            return Ok(());
        }
        // Only indentation becomes tabs. Spaces between words stay literal.
        let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
        for ch in text[..indent].chars() {
            column += if ch == '\t' {
                width - column % width
            } else {
                1
            };
        }
        let fill = "\t".repeat(column / width) + &" ".repeat(column % width);
        self.plan_replacement(line.start..line.start + indent, [BulkPart::Literal(&fill)])
    }

    fn column(
        &mut self,
        line: Range<usize>,
        column: usize,
        replace: usize,
        text: &str,
        pad: bool,
    ) -> Result<(), Error> {
        let content = contents(&self.body, line.clone()).into_owned();
        let edges: Vec<_> = content
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain([content.len()])
            .collect();
        let skipped = column.max(1) - 1;
        let Some(&start) = edges.get(skipped) else {
            if !pad {
                return Ok(());
            }
            let fill = " ".repeat(skipped - (edges.len() - 1)) + text;
            return self.plan_replacement(line.end..line.end, [BulkPart::Literal(&fill)]);
        };
        let end = edges[(skipped.saturating_add(replace)).min(edges.len() - 1)];
        let range = line.start + start..line.start + end;
        self.plan_replacement(range, [BulkPart::Literal(text)])
    }

    fn join(&mut self, range: &Range<usize>, separator: &str, trim: bool) -> Result<(), Error> {
        let mut previous: Option<usize> = None;
        for index in covered_lines(&self.body, range) {
            check(&self.cancel)?;
            let line = line_text(&self.body, index);
            let mut kept = line.clone();
            if trim {
                let text = contents(&self.body, line);
                let tail = text.trim_start_matches(horizontal_space);
                if tail.is_empty() {
                    continue;
                }
                kept.start += text.len() - tail.len();
                kept.end = kept.start + tail.trim_end_matches(horizontal_space).len();
            }
            if let Some(end) = previous.replace(kept.end) {
                self.plan_replacement(end..kept.start, [BulkPart::Literal(separator)])?;
            }
        }
        Ok(())
    }

    fn split(&mut self, range: &Range<usize>, separator: &str, trim: bool) -> Result<(), Error> {
        if separator.is_empty() {
            return Err(Error::EmptySeparator);
        }
        let text = contents(&self.body, range.clone()).into_owned();
        let blank = separator.chars().all(horizontal_space);
        let mut floor = 0;
        let mut found = text.match_indices(separator).map(|(at, _)| at).peekable();
        while let Some(at) = found.next() {
            check(&self.cancel)?;
            // Trimming after one blank separator takes in the blanks that
            // follow, so a run of them is one break, not a row of empty lines.
            let Some(before) = text.get(floor..at) else {
                continue;
            };
            let (mut from, mut to) = (at, at + separator.len());
            if trim {
                from = floor + before.trim_end_matches(horizontal_space).len();
                let after = &text[to..];
                to += after.len() - after.trim_start_matches(horizontal_space).len();
                // Any other separator still counts when it begins with a blank.
                if !blank && let Some(&next) = found.peek() {
                    to = to.min(next);
                }
            }
            floor = to;
            let range = range.start + from..range.start + to;
            self.plan_replacement(range, [BulkPart::Literal("\n")])?;
        }
        Ok(())
    }

    /// Items trade places while the spacing around each slot stays put.
    fn sort_items(&mut self, range: &Range<usize>, options: &SortItems) -> Result<(), Error> {
        if options.separator.is_empty() {
            return Err(Error::EmptySeparator);
        }
        let text = contents(&self.body, range.clone()).into_owned();
        let mut slots = Vec::new();
        let mut start = 0;
        for piece in text.split(&options.separator) {
            check(&self.cancel)?;
            let tail = piece.trim_start();
            let at = start + piece.len() - tail.len();
            slots.push(at..at + tail.trim_end().len());
            start += piece.len() + options.separator.len();
        }
        let key = |item: &Range<usize>| {
            let item = &text[item.clone()];
            if options.ignore_case {
                item.to_lowercase()
            } else {
                item.to_owned()
            }
        };
        let mut items: Vec<_> = slots.iter().map(|slot| (key(slot), slot.clone())).collect();
        if options.dedupe {
            let mut seen = HashSet::new();
            items.retain(|(key, _)| seen.insert(key.clone()));
        }
        items.sort_by(|(a, _), (b, _)| {
            let order = natural_cmp(a, b);
            if options.descending {
                order.reverse()
            } else {
                order
            }
        });
        let source = |item: &Range<usize>| range.start + item.start..range.start + item.end;
        let last = items.len() - 1;
        for (index, (_, item)) in items.iter().enumerate() {
            let mut slot = source(&slots[index]);
            if index == last {
                slot.end = source(&slots[slots.len() - 1]).end;
            }
            self.plan_replacement(slot, [BulkPart::Original(source(item))])?;
        }
        Ok(())
    }

    /// Greedy wrapping by display width. A break that already sits in the
    /// right place is left untouched, including its line ending.
    fn reflow(&mut self, range: &Range<usize>, width: usize) -> Result<(), Error> {
        let width = width.max(8);
        let body = self.body.clone();
        let mut paragraph: Option<Range<usize>> = None;
        for index in covered_lines(&body, range) {
            check(&self.cancel)?;
            let line = line_text(&body, index);
            if contents(&body, line.clone()).chars().all(horizontal_space) {
                if let Some(paragraph) = paragraph.take() {
                    self.reflow_paragraph(paragraph, width)?;
                }
            } else {
                paragraph.get_or_insert_with(|| line.clone()).end = line.end;
            }
        }
        paragraph.map_or(Ok(()), |paragraph| self.reflow_paragraph(paragraph, width))
    }

    fn reflow_paragraph(&mut self, range: Range<usize>, width: usize) -> Result<(), Error> {
        let text = contents(&self.body, range.clone()).into_owned();
        let units = wrap_units(&text);
        let Some(first) = units.first() else {
            return Ok(());
        };
        let measure = |text: &str| text.chars().map(display_width).sum::<usize>();
        let mut column = measure(&text[..first.end]);
        for pair in units.windows(2) {
            check(&self.cancel)?;
            let gap = pair[0].end..pair[1].start;
            let between = &text[gap.clone()];
            let unit = measure(&text[pair[1].clone()]);
            let joined = if between.contains('\n') {
                let wide = |ch: Option<char>| ch.is_some_and(|ch| display_width(ch) == 2);
                let tight = wide(text[..gap.start].chars().next_back())
                    && wide(text[gap.end..].chars().next());
                if tight { "" } else { " " }
            } else {
                between
            };
            let next = if column + measure(joined) + unit > width {
                column = unit;
                "\n"
            } else {
                column += measure(joined) + unit;
                joined
            };
            if next != between {
                let gap = range.start + gap.start..range.start + gap.end;
                self.plan_replacement(gap, [BulkPart::Literal(next)])?;
            }
        }
        Ok(())
    }

    /// Scans once and keeps only which lines were touched.
    fn matched_lines(
        &mut self,
        ranges: &[Range<usize>],
        filter: &Filter,
    ) -> Result<MatchedLines, Error> {
        if filter.pattern.is_empty() {
            return Err(Error::EmptyPattern);
        }
        let scope = SearchScope::selections(ranges.iter().cloned());
        let options = Options {
            case_sensitive: filter.case_sensitive,
            whole_word: false,
        };
        let (body, cancel) = (self.body.clone(), self.cancel.clone());
        let mut lines = MatchedLines::new(MAX_LINE_RUNS);
        let mut add = |hit| {
            check(&cancel)?;
            lines.add(&body, hit)
        };
        if filter.regex {
            let budget = Budget::new(&cancel);
            let subject = RegexSubject::stage(body.source(), &budget).map_err(Error::Regex)?;
            let query = RegexQuery {
                pattern: &filter.pattern,
                options,
                scope: &scope,
            };
            subject
                .replacements(query, "", None, &budget, |hit, _| add(hit))
                .map_err(regex_error)?;
        } else {
            let stopped = || cancel.load(AtomicOrdering::Acquire);
            let literal = Literal::try_new(&filter.pattern, options, stopped)
                .map_err(|_| texzi_document::Error::Cancelled)?
                .ok_or(Error::EmptyPattern)?;
            let scan = literal
                .scan(body.source(), 0, &scope, stopped, |hit| match add(hit) {
                    Ok(()) => ControlFlow::Continue(()),
                    Err(error) => ControlFlow::Break(error),
                })
                .map_err(|_| texzi_document::Error::Cancelled)?;
            if let ControlFlow::Break(error) = scan {
                return Err(error);
            }
        }
        self.stats.matches = lines.matches;
        Ok(lines)
    }

    fn filter(&mut self, ranges: &[Range<usize>], options: &Filter) -> Result<(), Error> {
        let matched = self.matched_lines(ranges, options)?;
        let mut runs = matched.runs.iter().peekable();
        for range in ranges.iter().filter(|range| !range.is_empty()) {
            // Ranges, lines and runs all ascend, so one pass meets them all.
            self.delete_lines(range, |index, _| {
                while runs.next_if(|run| run.end <= index).is_some() {}
                let hit = runs.peek().is_some_and(|run| run.start <= index);
                hit == options.drop
            })?;
        }
        Ok(())
    }

    /// Each range becomes the expanded matches, one per line.
    fn extract(&mut self, ranges: &[Range<usize>], options: &Extract) -> Result<(), Error> {
        if options.pattern.is_empty() {
            return Err(Error::EmptyPattern);
        }
        let cancel = self.cancel.clone();
        let budget = Budget::new(&cancel);
        let subject = RegexSubject::stage(self.body.source(), &budget).map_err(Error::Regex)?;
        for range in ranges.iter().filter(|range| !range.is_empty()) {
            // A final line break belongs to the text after the results.
            let ends_on_lf = self.body.source().byte(range.end - 1) == b'\n';
            let end = range.end - usize::from(ends_on_lf);
            let scope = SearchScope::selections(std::iter::once(range.start..end));
            let query = RegexQuery {
                pattern: &options.pattern,
                options: Options {
                    case_sensitive: options.case_sensitive,
                    whole_word: false,
                },
                scope: &scope,
            };
            let mut output = Extraction {
                at: range.start,
                started: false,
                held: Vec::new(),
            };
            let found = subject
                .replacements(
                    query,
                    &options.template,
                    None,
                    &budget,
                    |hit, replacement| {
                        let pieces = replacement.pieces().map(|piece| match piece {
                            Piece::Text(text) => BulkPart::Literal(text),
                            Piece::Source(range) => BulkPart::Original(range),
                        });
                        self.extracted(&mut output, hit.end, pieces)
                    },
                )
                .map_err(regex_error)?;
            self.stats.matches += found;
            // Without a match the text stays, so a mistyped pattern is harmless.
            if output.started {
                self.finish_extraction(output, end)?;
            }
        }
        Ok(())
    }

    /// Adds one line of output for a match and replaces the source up to its
    /// end. A zero-width match can end where the last one did. Its line then
    /// waits for the next edit, because one place takes a single replacement.
    fn extracted<'a>(
        &mut self,
        output: &mut Extraction,
        end: usize,
        pieces: impl Iterator<Item = BulkPart<'a>>,
    ) -> Result<(), Error> {
        let separator = std::mem::replace(&mut output.started, true);
        let pieces = separator
            .then_some(BulkPart::Literal("\n"))
            .into_iter()
            .chain(pieces);
        if end <= output.at {
            output.held.extend(pieces.map(Held::new));
            return Ok(());
        }
        let source = std::mem::replace(&mut output.at, end)..end;
        let held = std::mem::take(&mut output.held);
        let mut parts: Vec<BulkPart<'_>> = held.iter().map(Held::part).collect();
        for piece in pieces {
            parts.push(piece);
        }
        self.plan_replacement(source, parts)
    }

    fn finish_extraction(&mut self, output: Extraction, end: usize) -> Result<(), Error> {
        if output.at < end || !output.held.is_empty() {
            let held = output.held.iter().map(Held::part);
            self.plan_replacement(output.at..end, held)?;
        }
        Ok(())
    }
}

/// The hard limit on separate places one filter can touch. It caps the scan
/// at 32 MiB and the plan at as many deletions.
const MAX_LINE_RUNS: usize = 2_000_000;

/// Lines with a match, as runs of neighboring line indices. Matches arrive in
/// order, so a dense result needs one run per gap, not one entry per match.
struct MatchedLines {
    runs: Vec<Range<usize>>,
    limit: usize,
    /// End of the last run, in bytes.
    covered: usize,
    matches: u64,
}

impl MatchedLines {
    fn new(limit: usize) -> Self {
        Self {
            runs: Vec::new(),
            limit,
            covered: 0,
            matches: 0,
        }
    }

    fn add(&mut self, body: &Body, hit: Range<usize>) -> Result<(), Error> {
        self.matches += 1;
        if hit.start < self.covered && hit.end <= self.covered {
            return Ok(());
        }
        let first = line_at(body, hit.start);
        let last = line_at(body, hit.end.saturating_sub(1).max(hit.start));
        if let Some(run) = self.runs.last_mut()
            && first <= run.end
        {
            run.end = run.end.max(last + 1);
        } else if self.runs.len() < self.limit {
            self.runs.push(first..last + 1);
        } else {
            return Err(Error::PlanLimit);
        }
        self.covered = self.covered.max(line_bytes(body, last).end);
        Ok(())
    }
}

/// Where the extraction of one range stands.
struct Extraction {
    /// Source before this is already replaced.
    at: usize,
    started: bool,
    /// Output that no edit carries yet.
    held: Vec<Held>,
}

enum Held {
    Text(String),
    Source(Range<usize>),
}

impl Held {
    fn new(part: BulkPart<'_>) -> Self {
        match part {
            BulkPart::Literal(text) => Self::Text(text.to_owned()),
            BulkPart::Original(range) => Self::Source(range),
        }
    }

    fn part(&self) -> BulkPart<'_> {
        match self {
            Self::Text(text) => BulkPart::Literal(text),
            Self::Source(range) => BulkPart::Original(range.clone()),
        }
    }
}

fn regex_error(error: VisitError<Error>) -> Error {
    match error {
        VisitError::Search(error) => Error::Regex(error),
        VisitError::Visitor(error) => error,
    }
}

/// Length of the number that already starts the line, including its
/// indentation: the label about to be written, any number before the current
/// separator, or a common `1. `, `2)` or `3、`.
fn numbering(text: &str, label: &str, separator: &str) -> usize {
    // Replacing a label with itself can never lose text, so this also covers
    // separators that cannot be told apart from the number.
    if text.starts_with(label) {
        return label.len();
    }
    let number = text.trim_start_matches(horizontal_space);
    let digits = number.strip_prefix('-').unwrap_or(number);
    let mark = digits.trim_start_matches(|ch: char| ch.is_ascii_digit());
    if mark.len() == digits.len() {
        return 0;
    }
    let after = |separator: &str| {
        let rest = mark.strip_prefix(separator)?;
        // One mark between digits, as in `3.14`, `12:30` or `2024-01-01`,
        // belongs to the text.
        let joined = separator.chars().count() == 1
            && !matches!(separator, ")" | "、")
            && rest.starts_with(|ch: char| ch.is_ascii_digit());
        (!joined).then_some(rest)
    };
    // Digits of the separator would be taken from the number in front of it.
    let own = !separator.is_empty() && !separator.starts_with(|ch: char| ch.is_ascii_digit());
    let rest = own.then(|| after(separator)).flatten().or_else(|| {
        [".", ")", "、"]
            .into_iter()
            .find_map(after)
            .map(|rest| rest.trim_start_matches(horizontal_space))
    });
    rest.map_or(0, |rest| text.len() - rest.len())
}

/// Changes the letters of one selection without touching its line breaks.
pub(crate) fn convert_case(text: &str, case: Case) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let (body, end) = line
                .strip_suffix('\n')
                .map_or((line, ""), |body| (body, "\n"));
            let changed = match case {
                Case::Upper => body.to_uppercase(),
                Case::Lower => body.to_lowercase(),
                Case::Title => body.split_word_bounds().map(capitalize).collect(),
                _ => identifier(body, case),
            };
            changed + end
        })
        .collect()
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
    })
}

/// Punctuation outside identifiers and all surrounding space stay in place.
fn identifier(text: &str, case: Case) -> String {
    let lead = text.len() - text.trim_start().len();
    let core = text.trim();
    let words = identifier_words(core);
    if words.is_empty() {
        return text.to_owned();
    }
    let joined = match case {
        Case::Snake => words.join("_").to_lowercase(),
        Case::Kebab => words.join("-").to_lowercase(),
        Case::UpperSnake => words.join("_").to_uppercase(),
        _ => words
            .iter()
            .enumerate()
            .map(|(index, word)| {
                if index == 0 && case == Case::Camel {
                    word.to_lowercase()
                } else {
                    capitalize(word)
                }
            })
            .collect(),
    };
    format!("{}{joined}{}", &text[..lead], &text[lead + core.len()..])
}

/// Splits at separators and at lower-to-upper or acronym boundaries, so
/// `parseHTTPRequest` yields parse, HTTP, Request.
fn identifier_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for run in text.split(|ch: char| !ch.is_alphanumeric()) {
        let chars: Vec<char> = run.chars().collect();
        let mut word = String::new();
        for (index, &ch) in chars.iter().enumerate() {
            let boundary = ch.is_uppercase()
                && index > 0
                && (!chars[index - 1].is_uppercase()
                    || chars.get(index + 1).is_some_and(|next| next.is_lowercase()));
            if boundary && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.push(ch);
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words
}

fn convert_width(ch: char, to_half: bool) -> char {
    const SHIFT: u32 = 0xfee0;
    let code = ch as u32;
    let mapped = match (to_half, ch) {
        (true, '\u{3000}') => return ' ',
        (false, ' ') => return '\u{3000}',
        (true, '\u{ff01}'..='\u{ff5e}') => code - SHIFT,
        (false, '!'..='~') => code + SHIFT,
        _ => return ch,
    };
    char::from_u32(mapped).unwrap_or(ch)
}

const PUNCTUATION: [(char, char); 8] = [
    (',', '，'),
    ('.', '。'),
    (':', '：'),
    (';', '；'),
    ('?', '？'),
    ('!', '！'),
    ('(', '（'),
    (')', '）'),
];

/// Converts `line[at]`. Latin punctuation changes only beside Chinese text,
/// which leaves numbers, addresses and code alone.
fn convert_punctuation(line: &str, at: Range<usize>, to_chinese: bool) -> String {
    if !to_chinese {
        return line[at]
            .chars()
            .map(|ch| match ch {
                '、' => ',',
                '“' | '”' | '「' | '」' => '"',
                '‘' | '’' | '『' | '』' => '\'',
                '【' => '[',
                '】' => ']',
                _ => PUNCTUATION
                    .iter()
                    .find(|(_, chinese)| *chinese == ch)
                    .map_or(ch, |(latin, _)| *latin),
            })
            .collect();
    }
    let chinese = |ch: Option<char>| {
        ch.is_some_and(|ch| {
            display_width(ch) == 2 || matches!(ch, '“' | '”' | '‘' | '’' | '…' | '—')
        })
    };
    let mut converted = String::with_capacity(at.len());
    let mut open_quote = line[..at.start].matches('"').count() % 2 == 1;
    for (offset, ch) in line[at.clone()].char_indices() {
        let here = at.start + offset;
        let before = line[..here].chars().next_back();
        let after = line[here + ch.len_utf8()..].chars().next();
        let beside = chinese(before) || chinese(after);
        converted.push(match ch {
            '"' => {
                open_quote = !open_quote;
                match (beside, open_quote) {
                    (false, _) => ch,
                    (true, true) => '“',
                    (true, false) => '”',
                }
            }
            // A dot between Chinese and a letter or digit is usually a file
            // name or a version, not a full stop.
            '.' if after.is_some_and(|next| next.is_ascii_alphanumeric()) => ch,
            _ if beside => PUNCTUATION
                .iter()
                .find(|(latin, _)| *latin == ch)
                .map_or(ch, |(_, chinese)| *chinese),
            _ => ch,
        });
    }
    converted
}

fn normalize(text: &str, form: Normal) -> String {
    match form {
        Normal::Nfc => ComposingNormalizerBorrowed::new_nfc().normalize(text),
        Normal::Nfkc => ComposingNormalizerBorrowed::new_nfkc().normalize(text),
        Normal::Nfd => DecomposingNormalizerBorrowed::new_nfd().normalize(text),
        Normal::Nfkd => DecomposingNormalizerBorrowed::new_nfkd().normalize(text),
    }
    .into_owned()
}

/// Terminal-style columns: East Asian wide characters take two.
fn display_width(ch: char) -> usize {
    match ch as u32 {
        0x0300..=0x036f | 0x200b..=0x200d | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1faff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

/// Unbreakable pieces of a paragraph. Wide characters may break on either
/// side, except where that would strand closing or opening punctuation.
fn wrap_units(text: &str) -> Vec<Range<usize>> {
    const CLOSING: &str = "，。、；：？！）】》」』”’…—,.;:?!)]}%";
    const OPENING: &str = "（【《「『“‘([{";
    let mut units: Vec<Range<usize>> = Vec::new();
    let mut previous: Option<char> = None;
    for (at, grapheme) in text.grapheme_indices(true) {
        let ch = grapheme.chars().next().expect("nonempty grapheme");
        if ch.is_whitespace() {
            previous = None;
            continue;
        }
        let end = at + grapheme.len();
        let attached = previous.is_some_and(|before| {
            (display_width(before) != 2 && display_width(ch) != 2)
                || CLOSING.contains(ch)
                || OPENING.contains(before)
        });
        match units.last_mut().filter(|_| attached) {
            Some(unit) => unit.end = end,
            None => units.push(at..end),
        }
        previous = Some(ch);
    }
    units
}

#[cfg(test)]
mod tests;
