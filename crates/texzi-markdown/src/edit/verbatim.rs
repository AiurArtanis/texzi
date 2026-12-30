//! Text that is shown the way it is written: code, HTML, formulas and blocks
//! that this editor only knows as text. Every byte there is content, so keys
//! write what they say; only the markers around the block are added.
use super::{
    Caret, Command, Decline, Draft, Outcome, Place, Plan, Reply, gap,
    tree::{Dialect, Document, Kind, Spot, is_blank, line_end, line_start},
};
use std::ops::Range;

/// What Tab adds in code, as in every earlier version.
const STEP: usize = 4;

/// `lines` are the lines of the block without the markers of its containers.
pub(super) fn run(doc: &Document, lines: &[Range<usize>], caret: Caret, command: Command) -> Reply {
    let source = doc.source;
    let range = caret.range();
    let line = |at: usize| {
        lines
            .iter()
            .position(|line| line.start <= at && at <= line.end)
    };
    let (Some(first), Some(last)) = (line(range.start), line(range.end)) else {
        return Err(Decline::NotMine);
    };
    let leaf = match doc.spot(range.start) {
        Some(Spot::Leaf(leaf)) if doc.region(leaf) == lines => Some(leaf),
        _ => None,
    };
    let fences = Fences::of(source, lines);
    match command {
        Command::Enter | Command::SoftBreak => {
            let own = lines[first].clone();
            let before = &source[own.start..range.start];
            // Behind the closing fence a line of the text around it starts.
            let copies = !fences.has(first);
            let indent = &before[..before.len() - before.trim_start_matches([' ', '\t']).len()];
            let prefix = leaf.map_or_else(String::new, |leaf| {
                doc.continuation(leaf, line_start(source, own.start))
            });
            let text = format!("\n{prefix}{}", if copies { indent } else { "" });
            Ok(Outcome::Edit(Plan {
                caret: Caret::at(range.start + text.len()),
                edits: vec![(range, text)],
            }))
        }
        Command::Indent | Command::Outdent => {
            let mut draft = Draft::new(Place::Kept {
                at: range.end,
                after: true,
            });
            if command == Command::Indent && caret.empty() {
                if !fences.has(first) {
                    let own = &source[lines[first].clone()];
                    draft.replace(range, step(own));
                }
            } else {
                for i in first..=last {
                    let own = lines[i].clone();
                    // A selection that ends in front of a line leaves it alone.
                    if fences.has(i) || i > first && range.end == own.start {
                        continue;
                    }
                    let text = &source[own.clone()];
                    if command == Command::Indent {
                        if !is_blank(text) {
                            draft.replace(own.start..own.start, step(text));
                        }
                    } else {
                        let width = if text.starts_with('\t') {
                            1
                        } else {
                            text.bytes().take(STEP).take_while(|&b| b == b' ').count()
                        };
                        if width > 0 {
                            draft.replace(own.start..own.start + width, "");
                        }
                    }
                }
                let start = Place::Kept {
                    at: range.start,
                    after: range.start > lines[first].start,
                };
                if caret.anchor <= caret.head {
                    draft.anchor = start;
                } else {
                    (draft.anchor, draft.head) = (draft.head, start);
                }
                if caret.empty() {
                    draft.anchor = draft.head;
                }
            }
            if draft.edits.is_empty() {
                return Ok(Outcome::Select(caret));
            }
            Ok(Outcome::Edit(draft.finish(source)))
        }
        Command::Backspace if caret.empty() => {
            let at = caret.head;
            // A pair that nothing was written into yet goes as it came.
            if first == 0
                && lines.len() == 2
                && fences.closed
                && at == lines[0].end
                && source[lines[0].clone()].trim() == source[lines[1].clone()].trim()
            {
                return Ok(Outcome::Edit(Plan {
                    caret: Caret::at(at - 1),
                    edits: vec![(at - 1..lines[1].end, String::new())],
                }));
            }
            if at != lines[0].start {
                return Err(Decline::NotMine);
            }
            let line = line_start(source, at);
            if !gap::markers_only(&source[line..at]) {
                return Err(Decline::NotMine);
            }
            leaf.ok_or(Decline::NotMine)
                .and_then(|leaf| gap::before(doc, leaf, at))
                .or_else(|_| {
                    let above = (0..line).rev().find(|&i| {
                        source.is_char_boundary(i)
                            && !matches!(source.as_bytes()[i], b' ' | b'\t' | b'\n' | b'>')
                    });
                    let to = above.map_or(at, |i| line_end(source, i));
                    Ok(Outcome::Select(Caret::at(to)))
                })
        }
        Command::Delete if caret.empty() && caret.head == lines[lines.len() - 1].end => leaf
            .ok_or(Decline::NotMine)
            .and_then(|leaf| gap::behind(doc, leaf, caret.head))
            .or(Ok(Outcome::Select(caret))),
        _ => Err(Decline::NotMine),
    }
}

/// One step of indentation, in the way the line already spells it.
fn step(line: &str) -> String {
    if line.starts_with('\t') {
        "\t".into()
    } else {
        " ".repeat(STEP)
    }
}

/// Which lines only open and close the block.
struct Fences {
    open: bool,
    closed: bool,
    last: usize,
}

impl Fences {
    fn of(source: &str, lines: &[Range<usize>]) -> Self {
        let mark = |line: &Range<usize>| {
            let line = &source[line.clone()];
            let text = line.trim_start_matches(' ');
            if line.len() - text.len() > 3 {
                return None;
            }
            ['`', '~', '$'].into_iter().find_map(|mark| {
                let count = text.chars().take_while(|&ch| ch == mark).count();
                let least = if mark == '$' { 2 } else { 3 };
                (count >= least).then(|| (mark, count, is_blank(&text[count..])))
            })
        };
        let open = lines.first().and_then(mark);
        let closed = lines.len() > 1
            && open.is_some_and(|(ch, count, _)| {
                lines
                    .last()
                    .and_then(mark)
                    .is_some_and(|(end, n, bare)| end == ch && n >= count && bare)
            });
        Self {
            open: open.is_some(),
            closed,
            last: lines.len().saturating_sub(1),
        }
    }

    fn has(&self, line: usize) -> bool {
        self.open && line == 0 || self.closed && line == self.last
    }
}

/// The code between the fences of a block with these lines.
pub(super) fn inside(source: &str, lines: &[Range<usize>]) -> Range<usize> {
    let fences = Fences::of(source, lines);
    let end = lines.last().map_or(0, |line| line.end);
    let first = lines
        .get(usize::from(fences.open))
        .map_or(end, |line| line.start);
    let last = match lines.len().checked_sub(1 + usize::from(fences.closed)) {
        Some(last) => lines[last].end,
        None => end,
    };
    first.min(end)..last.max(first.min(end))
}

/// A character that opens a code block, a formula or a comment also closes it.
/// What follows would otherwise turn into its content while the user types.
pub(super) fn open(source: &str, at: usize, text: &str) -> Reply {
    let (mark, end) = match text {
        "`" | "~" | "$" => (text, None),
        "-" => ("<!--", Some("-->")),
        _ => return Err(Decline::NotMine),
    };
    let line = line_start(source, at);
    let typed = format!("{}{text}", &source[line..at]);
    let least = match text {
        "$" => "$$".to_owned(),
        "-" => mark.to_owned(),
        _ => mark.repeat(3),
    };
    let lead = typed.strip_suffix(&*least).ok_or(Decline::NotMine)?;
    if lead.ends_with(mark) {
        return Err(Decline::NotMine);
    }
    let probe = format!("{}{text}{}", &source[..at], &source[at..]);
    let doc = Document::parse(&probe, Dialect::Editor).map_err(|_| Decline::NotMine)?;
    let at = at + text.len();
    let Some(Spot::Leaf(leaf)) = doc.spot(at) else {
        return Err(Decline::NotMine);
    };
    let lines = doc.region(leaf);
    let opens = match doc.blocks[leaf].kind {
        Kind::Code { fenced: true } | Kind::Math => end.is_none(),
        Kind::Html => end.is_some(),
        _ => false,
    } && lines.first().is_some_and(|line| {
        line.start <= at && at <= line.end && probe[line.start..at].trim() == least
    });
    if !opens {
        return Err(Decline::NotMine);
    }
    let (place, closing) = match end {
        Some(end) => (at, format!(" {end}")),
        None => {
            let prefix = doc.continuation(leaf, line_start(&probe, at));
            (line_end(&probe, at), format!("\n{prefix}{least}"))
        }
    };
    let typed = at - text.len();
    let edits = if place == at {
        vec![(typed..typed, format!("{text}{closing}"))]
    } else {
        let place = place - text.len();
        vec![(typed..typed, text.to_owned()), (place..place, closing)]
    };
    Ok(Outcome::Edit(Plan {
        edits,
        caret: Caret::at(at),
    }))
}
