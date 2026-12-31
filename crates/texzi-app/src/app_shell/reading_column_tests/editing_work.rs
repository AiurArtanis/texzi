//! What one key costs in the whole workbench (#129, #226, #279): real text
//! shaping, but no platform window, no disk write and no screen. The long run is
//! opt-in and belongs to `scripts/markdown_editing_work.py`, which makes the
//! samples, keeps every round and compares two builds. The short test guards the
//! counts, which are the same on every machine.
use super::*;
use crate::rich_projection::{FULL_PARSE_COUNT, focus::PLACE_BYTES, local_parse::FOLLOWED};
use nsh_core::{
    AttachmentAlignments, AttributedText, EventPayload, PayloadValue, TextEngine, TextLayout,
    TextLine, ViewKind,
};
use nsh_platform_windows::DWriteTextEngine;
use std::time::Duration;

/// Shaping work since the last look.
#[derive(Clone, Copy, Default)]
struct Shaped {
    prepared: usize,
    prepared_bytes: usize,
    laid_out: usize,
    laid_out_bytes: usize,
}

#[derive(Default)]
struct WorkEngine {
    native: DWriteTextEngine,
    shaped: Rc<Cell<Shaped>>,
}

impl WorkEngine {
    fn count(&self, change: impl FnOnce(&mut Shaped)) {
        let mut shaped = self.shaped.get();
        change(&mut shaped);
        self.shaped.set(shaped);
    }
}

impl TextEngine for WorkEngine {
    type Prepared = (<DWriteTextEngine as TextEngine>::Prepared, usize);

    fn prepare(&self, text: &AttributedText) -> Self::Prepared {
        self.prepare_aligned(text, &AttachmentAlignments::default())
    }
    fn prepare_aligned(&self, text: &AttributedText, a: &AttachmentAlignments) -> Self::Prepared {
        let bytes = text.text.len();
        self.count(|shaped| {
            shaped.prepared += 1;
            shaped.prepared_bytes += bytes;
        });
        (self.native.prepare_aligned(text, a), bytes)
    }
    fn measure(&self, p: &Self::Prepared, width: Option<Points>) -> Size<Points> {
        self.native.measure(&p.0, width)
    }
    fn layout(&self, p: &Self::Prepared, size: Size<Points>) -> TextLayout {
        self.count(|shaped| {
            shaped.laid_out += 1;
            shaped.laid_out_bytes += p.1;
        });
        self.native.layout(&p.0, size)
    }
    fn first_baseline(&self, p: &Self::Prepared, width: Points) -> Option<Points> {
        self.native.first_baseline(&p.0, width)
    }
    fn draws_colors_from_text(&self) -> bool {
        self.native.draws_colors_from_text()
    }
    fn lines(&self, l: &TextLayout) -> Vec<TextLine> {
        self.native.lines(l)
    }
}

/// Complete and partial readings of the Markdown text, and the bytes of the
/// partial ones.
fn reads() -> [usize; 3] {
    let (count, bytes) = FOLLOWED.get();
    // Finding the links of a text can read all of it as well.
    let (links, forms) = crate::rich_projection::Projection::link_parse_counts();
    [FULL_PARSE_COUNT.get() + links + forms, count, bytes]
}

#[derive(Clone)]
struct Case {
    text: String,
    at: usize,
    rich: bool,
    typewriter: bool,
    /// The place is in a heading: wait for its entry in the outline as well.
    outline: bool,
    keys: usize,
    /// Stops earlier when the rounds take longer.
    budget: Duration,
}

/// One key. The times are microseconds since the event.
struct Round {
    text: char,
    /// The document and its display have the character.
    handled: u128,
    /// The changed views are laid out.
    committed: u128,
    /// Nothing is left to do.
    settled: u128,
    /// The outline shows the heading with the character.
    outlined: Option<u128>,
    reads: [usize; 3],
    shaped: Shaped,
    /// Changes that a window would get.
    items: usize,
}

struct Work {
    opened: u128,
    top: f32,
    /// Changes and shaped texts while nothing happens.
    idle: (usize, usize),
    rounds: Vec<Round>,
}

thread_local! {
    static CASE: RefCell<Option<Case>> = const { RefCell::new(None) };
}

#[component]
fn WorkFixture() -> impl IntoElement {
    let shell = Shell::new();
    let case = CASE.take().unwrap();
    let doc = shell.add_with_mode(
        NativeView::fixture(&case.text),
        Some("work.md".into()),
        Some(case.rich),
    );
    if case.typewriter {
        shell.run("texzi.view.toggleTypewriter");
    }
    if case.outline {
        use crate::settings::{MINIMAP, OUTLINE_RANGE};
        let set = |id, value| assert!(shell.settings.apply(id, None, Some(value)));
        set(OUTLINE_RANGE, serde_json::json!([1, 6]));
        set(MINIMAP, "right".into());
    }
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

/// Waits until the outline has an entry. Its list scrolls where it asks to, as
/// a window would do it, and only has the entries near what it shows.
fn wait_for_entry(
    core: &mut Core<WorkEngine>,
    document: Option<nsh_core::NodeId>,
    label: &str,
    since: Instant,
) {
    let mut found = false;
    while !found {
        assert!(since.elapsed() < Duration::from_secs(20), "no {label:?}");
        std::thread::sleep(Duration::from_millis(1));
        let mut asked = Vec::new();
        settle_layout(core, |item| match item {
            MountItem::ViewProps { props, .. } => {
                found |= props.accessibility.label.as_deref() == Some(label);
            }
            MountItem::Command {
                id,
                command: nsh_core::Command::ScrollTo { y, .. },
            } if Some(id) != document => asked.push((id, y)),
            _ => {}
        });
        for (id, y) in asked {
            core.set_scroll_offset(id, Point::new(px(0.), y), u32::MAX);
        }
    }
}

fn measure(case: Case) -> Work {
    MOUNTED.with(|fixture| fixture.take());
    let window = Size::new(px(960.), px(720.));
    let engine = WorkEngine::default();
    let shaped = engine.shaped.clone();
    let mut core = Core::new(engine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    core.set_task_runtime(rt.handle().clone());
    CASE.set(Some(case.clone()));
    let start = Instant::now();
    core.mount_root(&Root::new::<WorkFixture>(|| ()).tokens(crate::origami::initial_tokens()));
    let mut inputs = Vec::new();
    let mut scroll = None;
    let mut extents = HashMap::new();
    let mut watch = |item: MountItem| match item {
        MountItem::Create {
            id,
            kind: ViewKind::Input,
        } => inputs.push(id),
        MountItem::ViewProps { id, props }
            if props.test_id.as_deref() == Some("rich-editor-document-scroll") =>
        {
            scroll = Some(id);
        }
        MountItem::ScrollContent { id, size } => {
            extents.insert(id, size);
        }
        _ => {}
    };
    settle_layout(&mut core, &mut watch);
    let opened = start.elapsed().as_micros();
    let (_shell, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());

    // The caret, and the text around it on screen.
    let (file, at, rich) = (doc.clone(), case.at, case.rich);
    inspect(&mut core, move || {
        let snapshot = file.source.snapshot().unwrap();
        if rich {
            let find = |p: &crate::rich_projection::Projection| p.rich_position(at);
            let pos = file.gate.with_visible_projection(snapshot.revision, find);
            let pos = pos.flatten().unwrap() as u32;
            let api = file.rich_reference.api::<RichEditorApi>().unwrap();
            api.set_selection(pos, pos);
        } else {
            // Through the editor, which would not know of a caret set in the
            // Store and refuse the first character.
            use nsh_base::editor::{EditorApi, EditorPosition, EditorSelection};
            let line = snapshot.rope.byte_to_line(at);
            let before = snapshot
                .rope
                .byte_slice(snapshot.rope.line_to_byte(line)..at);
            let column = before.to_string().encode_utf16().count();
            let caret = EditorPosition::new(line as u32, column as u32);
            let api = file.reference.api::<EditorApi>().unwrap();
            api.set_selections(vec![EditorSelection::caret(caret)]);
        }
    });
    settle_layout(&mut core, &mut watch);
    let mut top = 0.;
    if let Some(scroll) = scroll.filter(|_| case.rich) {
        for _ in 0..12 {
            let content = extents.get(&scroll).copied();
            let viewport = core.measure(scroll).unwrap().frame.size;
            let file = doc.clone();
            let (seen, y) = inspect(&mut core, move || {
                let api = file.rich_reference.api::<RichEditorApi>().unwrap();
                let pos = api.selection().head as usize;
                let caret = file.gate.session().coords_at_pos(pos);
                let y = caret.map_or(0., |caret| (caret.origin.y.0 - 200.).max(0.));
                api.set_scroll_top(y);
                (api.viewport_caret_top(), y)
            });
            if let Some(seen) = seen.filter(|top| (0. ..viewport.height.0).contains(top)) {
                top = seen;
                break;
            }
            let offset = Point::new(px(0.), px(y));
            core.set_scroll_offset(scroll, offset, u32::MAX);
            let mut payload = vec![
                ("offset", PayloadValue::Point(offset)),
                ("size", PayloadValue::Size(viewport)),
            ];
            payload.extend(content.map(|size| ("contentSize", PayloadValue::Size(size))));
            core.component_event(scroll, EventKind::Scroll, &EventPayload::Map(payload));
            settle_layout(&mut core, |item| {
                if let MountItem::ScrollContent { id, size } = item {
                    extents.insert(id, size);
                }
            });
        }
    }

    // The first characters find the input of the document and warm up. The
    // platform reports all text that the hidden input holds.
    let held = RefCell::new(String::new());
    let send = |core: &mut Core<WorkEngine>, input, text: char| {
        held.borrow_mut().push(text);
        let text = EventPayload::Text {
            text: held.borrow().clone(),
            count: 1,
        };
        core.component_event(input, EventKind::ChangeText, &text)
    };
    let emptied = |item: &MountItem| {
        if let MountItem::InputValue { text, .. } = item {
            held.replace(text.to_string());
        }
    };
    let text = |core: &mut Core<WorkEngine>, doc: &Rc<Document>| {
        let file = doc.clone();
        inspect(core, move || file.source.snapshot().unwrap().rope.clone())
    };
    let mut expected = case.text.clone();
    let mut end = case.at;
    let input = inputs.iter().copied().find(|&input| {
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        core.component_event(input, EventKind::Focus, &EventPayload::None);
        held.take();
        send(&mut core, input, 'a');
        settle_layout(&mut core, |item| emptied(&item));
        text(&mut core, &doc).len_bytes() > case.text.len()
    });
    let input = input.expect("the input of the document");
    for key in ['a', 'b', 'c'] {
        if key != 'a' {
            assert!(send(&mut core, input, key));
            settle_layout(&mut core, |item| emptied(&item));
        }
        expected.insert(end, key);
        end += 1;
    }
    let typed = text(&mut core, &doc).to_string();
    if typed != expected {
        let pairs = typed.bytes().zip(expected.bytes());
        let at = pairs.take_while(|(a, b)| a == b).count();
        let near = |text: &str| {
            let bytes = &text.as_bytes()[at.saturating_sub(20)..text.len().min(at + 40)];
            String::from_utf8_lossy(bytes).into_owned()
        };
        panic!("at {at}: {:?} for {:?}", near(&typed), near(&expected));
    }

    // Past the pause after which the outline and the statistics follow.
    std::thread::sleep(Duration::from_millis(400));
    settle_layout(&mut core, |_| {});
    std::thread::sleep(Duration::from_millis(100));
    settle_layout(&mut core, |_| {});
    shaped.set(Shaped::default());
    let mut idle = 0;
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        settle_layout(&mut core, |_| idle += 1);
    }
    let idle = (idle, shaped.get().prepared);

    let mut rounds = Vec::new();
    let began = Instant::now();
    for i in 0..case.keys {
        if began.elapsed() > case.budget {
            break;
        }
        let key = b"defghij "[i % 8] as char;
        let before = reads();
        shaped.set(Shaped::default());
        let mut items = 0;
        let start = Instant::now();
        assert!(send(&mut core, input, key));
        let handled = start.elapsed().as_micros();
        core.run_component_tasks();
        core.run_frame(Instant::now());
        for item in core.commit().map_or_else(Vec::new, |batch| batch.items) {
            emptied(&item);
            items += 1;
        }
        let committed = start.elapsed().as_micros();
        settle_layout(&mut core, |item| {
            emptied(&item);
            items += 1;
        });
        let settled = start.elapsed().as_micros();
        let after = reads();
        let shaped = shaped.get();
        expected.insert(end, key);
        end += 1;
        let outlined = case.outline.then(|| {
            // The label of an entry is its level and its text.
            let line = expected[..end].rfind('\n').map_or(0, |at| at + 1);
            let line = expected[line..].lines().next().unwrap();
            let (marker, title) = line.split_once(' ').unwrap();
            let label = format!("H{} {}", marker.len(), title.trim_end());
            wait_for_entry(&mut core, scroll, &label, start);
            start.elapsed().as_micros()
        });
        rounds.push(Round {
            text: key,
            handled,
            committed,
            settled,
            outlined,
            reads: std::array::from_fn(|i| after[i] - before[i]),
            shaped,
            items,
        });
    }
    assert!(
        text(&mut core, &doc) == expected,
        "every character is there"
    );
    Work {
        opened,
        top,
        idle,
        rounds,
    }
}

/// See `scripts/markdown_editing_work.py`.
#[test]
#[ignore = "opt-in measurement, run by scripts/markdown_editing_work.py"]
fn measure_editing_work() {
    use std::io::Write;
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
    let view = var("TEXZI_WORK_VIEW");
    let work = measure(Case {
        text: std::fs::read_to_string(var("TEXZI_WORK_SAMPLE")).unwrap(),
        at: var("TEXZI_WORK_AT").parse().unwrap(),
        rich: view != "source",
        typewriter: view == "typewriter",
        outline: view == "outline",
        keys: var("TEXZI_WORK_KEYS").parse().unwrap(),
        budget: Duration::from_secs(var("TEXZI_WORK_SECONDS").parse().unwrap()),
    });
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(var("TEXZI_WORK_OUT"))
        .unwrap();
    let mut out = std::io::BufWriter::new(file);
    let head = serde_json::json!({
        "schema": 1, "opened_us": work.opened, "caret_top": work.top,
        "idle_items": work.idle.0, "idle_prepared": work.idle.1, "rounds": work.rounds.len(),
    });
    writeln!(out, "{head}").unwrap();
    for (i, round) in work.rounds.iter().enumerate() {
        let line = serde_json::json!({
            "round": i,
            "text": round.text,
            "handled_us": round.handled,
            "committed_us": round.committed,
            "settled_us": round.settled,
            "outlined_us": round.outlined,
            "complete_reads": round.reads[0],
            "partial_reads": round.reads[1],
            "partial_bytes": round.reads[2],
            "prepared": round.shaped.prepared,
            "prepared_bytes": round.shaped.prepared_bytes,
            "laid_out": round.shaped.laid_out,
            "laid_out_bytes": round.shaped.laid_out_bytes,
            "items": round.items,
        });
        writeln!(out, "{line}").unwrap();
    }
    out.flush().unwrap();
}

#[test]
fn a_key_in_a_long_text_reads_and_shapes_only_its_neighbourhood() {
    let paragraph = |i: usize| {
        let link = if i % 3 == 0 { "[链接](other.md)" } else { "" };
        format!("第 {i} 段 **粗体** and {} {link}\n\n", "x".repeat(40))
    };
    let text: String = (0..600).map(paragraph).collect();
    for near in [0, 300, 599] {
        let start = text.find(&format!("第 {near} 段")).unwrap();
        let at = start + text[start..].find("xxx").unwrap() + 1;
        let work = measure(Case {
            text: text.clone(),
            at,
            rich: true,
            typewriter: false,
            outline: false,
            keys: 16,
            budget: Duration::MAX,
        });
        assert_eq!(work.rounds.len(), 16);
        // The caret may blink once.
        let (items, prepared) = work.idle;
        assert!(items <= 1 && prepared == 0, "idle: {items} {prepared}");
        for (i, round) in work.rounds.iter().enumerate() {
            let [complete, partial, bytes] = round.reads;
            let Shaped {
                prepared,
                laid_out_bytes,
                ..
            } = round.shaped;
            let context = format!(
                "paragraph {near}, key {i}: {:?} {prepared} {laid_out_bytes}",
                round.reads
            );
            assert_eq!(complete, 0, "{context}");
            assert!(partial <= 1 && bytes < 1_000, "{context}");
            assert!(prepared < 40 && laid_out_bytes < 4_000, "{context}");
        }
    }
}

/// The long run also types into the source view and waits for the outline.
#[test]
fn each_view_of_the_measurement_takes_its_characters() {
    let text = "above\n\n# Heading 汉字 one\n\ntext\n\n## Heading two\n\nmore\n";
    for (rich, typewriter, outline) in [
        (true, false, false),
        (true, true, false),
        (false, false, false),
        (true, false, true),
    ] {
        let work = measure(Case {
            at: text.find("字").unwrap(),
            text: text.to_owned(),
            rich,
            typewriter,
            outline,
            keys: 2,
            budget: Duration::MAX,
        });
        assert_eq!(work.rounds.len(), 2);
        for round in &work.rounds {
            assert_eq!(round.outlined.is_some(), outline);
        }
    }
}

/// One paragraph of 80,000 characters is not read again either, and is laid
/// out once.
#[test]
fn a_key_in_a_very_long_paragraph_stays_a_local_edit() {
    let text = format!(
        "Above\n\n{}\n\nBelow\n",
        "word and more ".repeat(6_000).trim_end()
    );
    PLACE_BYTES.set(0);
    let work = measure(Case {
        at: text.len() / 2 + 1,
        text,
        rich: true,
        typewriter: false,
        outline: false,
        keys: 12,
        budget: Duration::MAX,
    });
    assert_eq!(work.rounds.len(), 12);
    for (i, round) in work.rounds.iter().enumerate() {
        let context = format!("key {i} {:?}: {:?}", round.text, round.reads);
        // A blank can start or end markup, so it may ask for a reading.
        let [complete, partial, _] = round.reads;
        assert!(
            complete + partial <= usize::from(round.text == ' '),
            "{context}"
        );
        assert!(round.shaped.laid_out < 12, "{context}");
    }
    // Neither does the caret's place need one.
    let bytes = PLACE_BYTES.get();
    assert!(bytes < 1_000, "{bytes}");
}
