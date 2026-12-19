//! One process measures one deterministic logical UTF-8 document.
//! Usage: measure 100KiB|1MiB|5MiB|20MiB prose|fences [--save-source NEW_FILE]
//! NDJSON goes to stdout. Capture the executable SHA, commit, compiler/profile
//! and process peak externally. Timings describe core queries, with no UI.
use ropey::Rope;
use std::{
    borrow::Cow,
    env,
    fs::OpenOptions,
    hint::black_box,
    io::Write,
    ops::Range,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};
use texzi_markdown::{
    analysis::AnalysisSnapshot,
    mapping::{self, DecodedLeaf, UnitEdges},
    outline::{self, OutlineError},
};

const SEED: u32 = 0x1490_7001;
const REVISION: u64 = 1;
const HOT_QUERIES: usize = 10_000;
const HEADER: &str = "# Core measurement\n\n[ref]: ./target.md\n\n";
const REFERENCE_ROW: &str = "[[Page|label]] [authored reference][ref]\n\n";
const PROSE: &str = "A&amp;B 汉😀 ";
const VISIBLE: &str = "A&B 汉😀 ";
const OPEN: &str = "~~~text\n";
const CLOSE: &str = "\n~~~";
const USAGE: &str = "usage: measure 100KiB|1MiB|5MiB|20MiB prose|fences [--save-source NEW_FILE]";

#[derive(Clone, Copy)]
enum Shape {
    Prose,
    Fences,
}

impl Shape {
    fn name(self) -> &'static str {
        match self {
            Self::Prose => "prose",
            Self::Fences => "fences",
        }
    }

    fn target_bytes(self) -> usize {
        match self {
            Self::Prose => 2048,
            Self::Fences => 64 * 1024,
        }
    }
}

struct Fixture {
    text: String,
    mapped: Vec<Range<usize>>,
}

// Real sibling paragraphs or fenced code blocks of up to 64 KiB; the exact
// size includes one definition and both kinds of reference per payload.
// Only leftover bytes too small for a complete final group become trivia.
fn fixture(bytes: usize, shape: Shape) -> Fixture {
    let mut text = String::with_capacity(bytes);
    text.push_str(HEADER);
    let mut mapped = Vec::new();
    let mut state = SEED;
    let (start_marker, end_marker) = match shape {
        Shape::Prose => (PROSE, ""),
        Shape::Fences => (OPEN, CLOSE),
    };
    let overhead = REFERENCE_ROW.len() + start_marker.len() + end_marker.len() + 2;
    while bytes - text.len() > overhead {
        let fill = (bytes - text.len() - overhead).min(shape.target_bytes());
        text.push_str(REFERENCE_ROW);
        let start = text.len();
        text.push_str(start_marker);
        let mut left = fill;
        while left != 0 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let ch = char::from(b'a' + ((state >> 16) % 26) as u8);
            let n = left.min(127);
            text.extend(std::iter::repeat_n(ch, n));
            left -= n;
            if left != 0 {
                text.push(match shape {
                    Shape::Prose => ' ',
                    Shape::Fences => '\n',
                });
                left -= 1;
            }
        }
        text.push_str(end_marker);
        mapped.push(start..text.len());
        text.push_str("\n\n");
    }
    text.extend(std::iter::repeat_n(' ', bytes - text.len()));
    Fixture { text, mapped }
}

fn fingerprint(source: &str) -> u64 {
    source.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

fn measure_queries(snapshot: &AnalysisSnapshot, links: usize) -> Result<(), String> {
    if snapshot.ready_wiki().is_some() || snapshot.ready_outline().is_some() {
        return Err("expected a fresh revision".into());
    }
    let start = Instant::now();
    let wiki = snapshot.wiki().ok_or("wiki parser returned no index")?;
    let cold = start.elapsed();
    if wiki.links().len() != links {
        return Err(format!(
            "expected {links} wiki links, observed {}",
            wiki.links().len()
        ));
    }
    let start = Instant::now();
    for _ in 0..HOT_QUERIES {
        let cached = black_box(snapshot).wiki().ok_or("lost cached wiki index")?;
        if !std::ptr::eq(cached, wiki) {
            return Err("different wiki indexes for one revision".into());
        }
    }
    let hot = start.elapsed();
    println!(
        r#"{{"stage":"wiki","cold_calls":1,"cold_ns":{},"same_revision_cache_calls":{},"same_index_hits":{},"hot_total_ns":{},"links":{}}}"#,
        cold.as_nanos(),
        HOT_QUERIES,
        HOT_QUERIES,
        hot.as_nanos(),
        links
    );

    let over_budget = snapshot.outline_exceeds_budget();
    let start = Instant::now();
    let outline = snapshot.outline();
    let elapsed = start.elapsed();
    let (result, count, truncated) = match outline {
        Ok((entries, truncated)) if !over_budget && entries.len() == 1 => {
            ("ready", entries.len(), truncated)
        }
        Err(OutlineError::Limited) if over_budget => ("limited", 0, false),
        other => return Err(format!("unexpected outline for fixture: {other:?}")),
    };
    println!(
        r#"{{"stage":"outline","calls":1,"budget_bytes":{},"over_budget":{},"result":"{}","returned_headings":{},"truncated":{},"ns":{}}}"#,
        outline::MAX_BYTES,
        over_budget,
        result,
        count,
        truncated,
        elapsed.as_nanos()
    );
    Ok(())
}

// Time the production decoder and binder on each complete generated payload
// separately. The fixture supplies its expected rendered text, just as a view
// adapter does; creating that witness, extracting Rope slices and selecting
// probe positions are outside the reported intervals.
fn measure_mapping(source: &Rope, spans: &[Range<usize>], shape: Shape) -> Result<(), String> {
    let mut build_time = Duration::ZERO;
    let mut query_time = Duration::ZERO;
    let (mut source_bytes, mut units_total, mut queries) = (0, 0, 0);
    for span in spans {
        let raw = source.byte_slice(span.clone()).to_string();
        let visible: Cow<'_, str> = match shape {
            Shape::Prose => Cow::Owned(format!(
                "{VISIBLE}{}",
                raw.strip_prefix(PROSE).ok_or("prose prefix")?
            )),
            Shape::Fences => Cow::Borrowed(
                raw.strip_prefix(OPEN)
                    .and_then(|s| s.strip_suffix(CLOSE))
                    .ok_or("fence delimiters")?,
            ),
        };
        let start = Instant::now();
        let leaf = match shape {
            Shape::Prose => DecodedLeaf::prose(&raw, &visible, span.start),
            Shape::Fences => DecodedLeaf::block_code(&raw, &visible, span.start, 0),
        }
        .ok_or_else(|| format!("unmapped payload {}..{}", span.start, span.end))?;
        let units = mapping::bind_text(&[(0, visible.as_ref())], vec![leaf])
            .ok_or("leaf binding failed")?;
        build_time += start.elapsed();
        units_total += units.len();
        source_bytes += span.len();
        let positions = [0, units.len() / 2, units.len() - 1]
            .map(|i| (units[i].source.start, units[i].rich.start));
        let edges = UnitEdges::new(&units, &[]);
        let start = Instant::now();
        for (byte, rich) in positions {
            if edges.to_source(black_box(rich)).sole_boundary() != Some(byte)
                || edges.to_rich(black_box(byte)).sole_boundary() != Some(rich)
            {
                return Err(format!("boundary mismatch in payload at {byte}"));
            }
        }
        query_time += start.elapsed();
        queries += 2 * positions.len();
    }
    println!(
        r#"{{"stage":"leaf_mapping","payloads":{},"source_span_bytes":{},"units":{},"build_total_ns":{},"boundary_queries":{},"query_total_ns":{}}}"#,
        spans.len(),
        source_bytes,
        units_total,
        build_time.as_nanos(),
        queries,
        query_time.as_nanos()
    );
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (size, shape, file) = match args.as_slice() {
        [size, shape] => (size, shape, None),
        [size, shape, flag, path] if flag == "--save-source" => (size, shape, Some(path)),
        _ => return Err(USAGE.into()),
    };
    let bytes = match size.to_str() {
        Some("100KiB") => 100 * 1024,
        Some("1MiB") => 1024 * 1024,
        Some("5MiB") => 5 * 1024 * 1024,
        Some("20MiB") => 20 * 1024 * 1024,
        _ => return Err(USAGE.into()),
    };
    let shape = match shape.to_str() {
        Some("prose") => Shape::Prose,
        Some("fences") => Shape::Fences,
        _ => return Err(USAGE.into()),
    };
    let Fixture { text, mapped } = fixture(bytes, shape);
    if let Some(path) = file {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(Path::new(path))
            .map_err(|e| e.to_string())?;
        out.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    println!(
        r#"{{"stage":"fixture","generator":"md020-v1","seed":{},"shape":"{}","logical_utf8_bytes":{},"fnv1a64":"{:016x}","generated_definitions":1,"generated_payloads":{},"max_filler_bytes":{},"crate_version":"{}","debug_assertions":{},"os":"{}","arch":"{}","revision":{}}}"#,
        SEED,
        shape.name(),
        text.len(),
        fingerprint(&text),
        mapped.len(),
        shape.target_bytes(),
        env!("CARGO_PKG_VERSION"),
        cfg!(debug_assertions),
        env::consts::OS,
        env::consts::ARCH,
        REVISION
    );
    let source = Rope::from_str(&text);
    drop(text);
    let snapshot = AnalysisSnapshot::new(REVISION, source.clone());
    measure_queries(&snapshot, mapped.len())?;
    measure_mapping(&source, &mapped, shape)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
