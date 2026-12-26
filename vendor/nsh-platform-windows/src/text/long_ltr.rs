//! Long simple left-to-right text. DirectWrite's cost rises steeply with
//! the number of script/font runs in one layout. Keep native shaping and
//! wrapping, but bound the layout after an independent word. Reject any
//! uncertain boundary and let the original layout handle the whole text.

use super::*;

// Below this size the extra native probes can cost more than full layout.
const MIN: usize = 768 * 1024;
// Very short layouts can use different fallback runs. Never leave a short
// last fragment, and never sub-divide into the small-layout regime.
const MIN_WINDOW: usize = 32 * 1024;
const WINDOW: usize = 48 * 1024;
const LOOKAHEAD: usize = 512;

/// Attached only to the Prepared that owns this text, font and direction.
/// No data from another edit or document is considered.
pub(super) struct Cache {
    #[cfg(test)]
    pub joins: Vec<u32>,
    pub width: f32,
    pub recording: Recording,
    pub layout: Option<TextLayout>,
}

pub(super) struct Plan {
    #[cfg(test)]
    pub joins: Vec<u32>,
    pub width: f32,
    pub recording: Recording,
    pub lines: Vec<DWRITE_LINE_METRICS>,
}

pub(super) fn eligible(t: &AttributedText, rtl: bool, len: usize) -> bool {
    let [span] = t.spans.as_slice() else {
        return false;
    };
    len >= MIN
        && !t.no_wrap
        && span.start == 0
        && span.end as usize == len
        && !rtl
        && !t.rtl
        && matches!(t.align, TextAlign::Auto | TextAlign::Left)
        && t.max_lines == 0
        && t.attachments.is_empty()
        && !span.style.italic
        && !span.style.hidden
        && span.style.letter_spacing.0 == 0.
        && span.style.font_variant.0 == 0
        && t.text
            .contains(|ch: char| matches!(ch, '\u{4e00}'..='\u{9fff}'))
        && t.text.chars().all(|ch| match ch {
            ' '..='~' | '\u{4e00}'..='\u{9fff}' | '\u{1f600}'..='\u{1f64f}' => true,
            punctuation => "，。！？：；、（）“”‘’《》·…—".contains(punctuation),
        })
}

fn han(c: u16) -> bool {
    (0x4e00..=0x9fff).contains(&c)
}
fn strong(c: u16) -> bool {
    han(c) || u8::try_from(c).is_ok_and(|c| c.is_ascii_alphabetic())
}

type Local = (IDWriteTextLayout, Vec<DWRITE_LINE_METRICS>, f32);

fn local(
    engine: &DWriteTextEngine,
    p: &Prepared,
    from: usize,
    to: usize,
    width: f32,
) -> Option<Local> {
    let format = p.format.as_ref()?;
    // One full span, with exactly the format's family, weight, size and
    // native fallback. No typography override or inline objects.
    // SAFETY: a live format and a slice at UTF-16 character boundaries.
    let layout = unsafe {
        engine
            .factory
            .CreateTextLayout(&p.text[from..to], format, width, UNBOUNDED)
    }
    .ok()?;
    let mut lines = Vec::new();
    if !line_metrics(&layout, &mut lines)
        || lines
            .iter()
            .any(|l| l.isTrimmed.as_bool() || l.newlineLength != 0 || l.length == 0)
        || lines.iter().map(|l| l.length as usize).sum::<usize>() != to - from
    {
        return None;
    }
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: COM fills a local out parameter on this engine thread.
    unsafe { layout.GetMetrics(&mut metrics) }.ok()?;
    Some((layout, lines, metrics.widthIncludingTrailingWhitespace))
}

fn same_lines(a: &[DWRITE_LINE_METRICS], b: &[DWRITE_LINE_METRICS]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.length == b.length
                && a.trailingWhitespaceLength == b.trailingWhitespaceLength
                && a.height == b.height
                && a.baseline == b.baseline
        })
}

fn matches_run(a: &RawRun, b: &RawRun) -> bool {
    a.face == b.face
        && a.size == b.size
        && a.bidi == b.bidi
        && a.glyphs == b.glyphs
        && a.advances == b.advances
        && a.offsets == b.offsets
        && a.indices == b.indices
}

fn window_end(text: &[u16], from: usize) -> Option<usize> {
    if text.len() - from <= WINDOW + LOOKAHEAD + MIN_WINDOW {
        return Some(text.len());
    }
    ((from + WINDOW)..(from + WINDOW + LOOKAHEAD)).find(|&k| text[k - 1] == 32 && strong(text[k]))
}

// The last non-final probe must cut within one final window of the
// end. Its lexical end precedes the minimum tail, and the overlap has
// at least three nonempty lines. Two boundaries are necessary, never
// sufficient: DirectWrite must still validate every actual join.
fn possible_tail(text: &[u16]) -> bool {
    let end = text.len() - MIN_WINDOW;
    let start = end - WINDOW - LOOKAHEAD;
    let boundary = |k: &usize| text[*k - 1] == 32 && strong(text[*k]);
    (start..end)
        .find(boundary)
        .is_some_and(|first| (first + 3..end).any(|k| boundary(&k)))
}

pub(super) fn plan(engine: &DWriteTextEngine, p: &Prepared, width: f32) -> Option<Plan> {
    if !width.is_finite() || width < 96. || width > 4096. {
        return None;
    }
    let mut out = Plan {
        #[cfg(test)]
        joins: Vec::new(),
        width: 0.,
        recording: Recording::default(),
        lines: Vec::new(),
    };
    // One plan, one width and one format. Only carry layouts to the
    // immediate next iteration after proving the whole probe identical.
    let mut repeated: Option<(Local, Local)> = None;
    let mut from = 0;
    let mut lookahead = Vec::new();
    let mut seam = Vec::new();
    while from < p.text.len() {
        let end = window_end(&p.text, from)?;
        if from == 0 && end < p.text.len() && !possible_tail(&p.text) {
            return None;
        }
        let (probe, prefix) = match repeated.take() {
            Some((probe, prefix)) => (probe, Some(prefix)),
            None => (local(engine, p, from, end, width)?, None),
        };
        let (layout, lines, w) = probe;
        if !same_lines(&lookahead, lines.get(..lookahead.len())?) {
            return None;
        }
        let mut next_seam = Vec::new();
        let (to, layout, lines, w) = if end == p.text.len() {
            (end, layout, lines, w)
        } else {
            // The probe has at least two following complete lines. Cut
            // only at a real native wrap following an ordinary space.
            let mut next = end;
            let mut cut = None;
            for (i, line) in lines.iter().enumerate().rev() {
                next -= line.length as usize;
                if i + 3 <= lines.len()
                    && next >= from + MIN_WINDOW
                    && p.text[next - 1] == 32
                    && strong(p.text[next])
                {
                    cut = Some((i, next));
                    break;
                }
            }
            let (i, to) = cut?;
            lookahead = lines[i..i + 2].to_vec();
            // The same run geometry must survive the join on both sides.
            let edge = (i - 1) as f32 * PITCH + PITCH_BASELINE;
            let band = Some((edge, edge + 2. * PITCH));
            let (probe, true) = DWriteTextEngine::record_band(&layout, &[], band) else {
                return None;
            };
            for mut run in probe.runs {
                for index in &mut run.indices {
                    *index += from as u32;
                }
                run.y += out.lines.len() as f32 * PITCH;
                next_seam.push(run);
            }
            if next_seam.is_empty() {
                return None;
            }
            // Do not count any width or trailing spaces from a probe's
            // artificial tail. Native metrics on the exact prefix win.
            let kept = match prefix {
                Some(kept) => kept,
                None => local(engine, p, from, to, width)?,
            };
            if !same_lines(&lines[..i], &kept.1) {
                return None;
            }
            // The cut depends only on the probe's own native lines and
            // characters. The next probe must have the same full extent
            // including its overlap. A final layout has different edges.
            let next_end = window_end(&p.text, to)?;
            if next_end != p.text.len() && p.text[from..end] == p.text[to..next_end] {
                repeated = Some(((layout, lines, w), kept.clone()));
            }
            (to, kept.0, kept.1, kept.2)
        };
        let (recording, true) = DWriteTextEngine::record_checked(&layout, &[]) else {
            return None;
        };
        if recording.next as usize != to - from {
            return None;
        }
        let before = out.recording.runs.len();
        for mut run in recording.runs {
            if run.bidi != 0 || run.sign {
                return None;
            }
            for i in &mut run.indices {
                *i += from as u32;
            }
            run.y += out.lines.len() as f32 * PITCH;
            out.recording.runs.push(run);
        }
        if !seam.is_empty() {
            let y = (out.lines.len() - 1) as f32 * PITCH + PITCH_BASELINE;
            let start = out.recording.runs[..before].partition_point(|r| r.y < y);
            let joined = &out.recording.runs[start..];
            let count = joined.partition_point(|r| r.y <= y + 2. * PITCH);
            if count != seam.len()
                || !joined[..count]
                    .iter()
                    .zip(&seam)
                    .all(|(a, b): (&RawRun, &RawRun)| a.x == b.x && a.y == b.y && matches_run(a, b))
            {
                return None;
            }
        }
        #[cfg(test)]
        if to < p.text.len() {
            out.joins.push(to as u32);
        }
        // The original native paragraph also has a finite height limit.
        // Keep y projection exact and let it own any overflow decision.
        if (out.lines.len() + lines.len()) as f32 * PITCH >= UNBOUNDED {
            return None;
        }
        seam = next_seam;
        out.lines.extend(lines);
        out.width = out.width.max(w);
        from = to;
    }
    out.recording.next = from as u32;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sample(s: &str, size: f32, no_wrap: bool) -> AttributedText {
        let mut text = AttributedText::default();
        text.no_wrap = no_wrap;
        let mut style = ResolvedTextStyle::default();
        style.font_size = px(size);
        text.push(s, style);
        text
    }

    #[test]
    fn complex_context_stays_on_the_original_path() {
        let mut s = "abc 汉字 ".repeat(120_000);
        let n = s.len();
        for suffix in [
            "e\u{301}",
            "o\u{fb03}ce",
            "👨\u{200d}👩",
            "א",
            "ع",
            "a\u{202e}",
            "\r",
            "\n",
            "\t",
            "\u{ad}",
            "\u{fe0f}",
        ] {
            s.truncate(n);
            s.push_str(suffix);
            let t = sample(&s, 16., false);
            assert!(!eligible(&t, false, s.encode_utf16().count()));
        }
        s.truncate(n);
        let mut t = sample(&s, 16., false);
        let len = s.encode_utf16().count();
        assert!(eligible(&t, false, len));
        assert!(!eligible(&t, true, len));
        t.no_wrap = true;
        assert!(!eligible(&t, false, len));
        t.no_wrap = false;
        t.align = TextAlign::Justify;
        assert!(!eligible(&t, false, len));
        t.align = TextAlign::Left;
        t.max_lines = 1;
        assert!(!eligible(&t, false, len));
        t.max_lines = 0;
        t.spans[0].style.font_variant.0 = 1;
        assert!(!eligible(&t, false, len));
        t.spans[0].style.font_variant.0 = 0;
        t.spans[0].style.italic = true;
        assert!(!eligible(&t, false, len));
    }

    #[test]
    #[ignore = "opt-in long input with no independent word boundaries"]
    fn no_join_uses_the_native_whole_layout() {
        let engine = DWriteTextEngine::default();
        let text = "汉".repeat(MIN);
        let p = engine.prepare(&sample(&text, 16., false));
        assert!(p.long_ltr);
        let layout = engine.layout(&p, Size::new(px(586.), px(1000.)));
        assert!(p.windowed.borrow().is_none());
        let lines = engine.lines(&layout);
        assert_eq!(lines.last().unwrap().end as usize, MIN);
        let mut whole = engine.prepare(&sample(&text, 16., false));
        whole.long_ltr = false;
        assert_eq!(
            lines,
            engine.lines(&engine.layout(&whole, Size::new(px(586.), px(1000.))))
        );
    }

    #[test]
    fn last_probe_needs_two_independent_boundaries() {
        let mut units = vec![0x6c49; MIN];
        let k = MIN - MIN_WINDOW - WINDOW - LOOKAHEAD;
        units[k - 1] = 32;
        assert!(!possible_tail(&units));
        units[k + 1] = 32;
        assert!(!possible_tail(&units));
        units[k + 1] = 0x6c49;
        units[k + 2] = 32;
        assert!(possible_tail(&units));
        units[k + 2] = 0x6c49;
        units[MIN - MIN_WINDOW - 1] = 32;
        assert!(!possible_tail(&units));
    }

    #[test]
    fn filtered_probe_matches_whole_recording_and_end_offset() {
        let engine = DWriteTextEngine::default();
        let text = sample(&"中文 Eng 😀   ".repeat(1024), 16., false);
        let p = engine.prepare(&text);
        let (layout, lines, _) = local(&engine, &p, 0, p.text.len(), 586.).unwrap();
        assert!(lines.len() > 8);
        let edge = 5. * PITCH + PITCH_BASELINE;
        let high = edge + 2. * PITCH;
        let (all, ok) = DWriteTextEngine::record_checked(&layout, &[]);
        assert!(ok);
        let (band, ok) = DWriteTextEngine::record_band(&layout, &[], Some((edge, high)));
        assert!(ok);
        assert_eq!(band.next, all.next);
        let want: Vec<_> = all
            .runs
            .iter()
            .filter(|r| edge <= r.y && r.y <= high)
            .collect();
        assert!(!want.is_empty() && want.len() < all.runs.len());
        assert_eq!(want.len(), band.runs.len());
        for (r, b) in want.into_iter().zip(&band.runs) {
            assert_eq!((r.x, r.y, r.sign), (b.x, b.y, b.sign));
            assert!(matches_run(r, b));
        }
    }

    #[test]
    #[ignore = "opt-in varying mixed prose and non-joining tail"]
    fn mixed_office_log_and_distant_last_word() {
        use std::fmt::Write;
        let engine = DWriteTextEngine::default();
        let mut body = String::new();
        let mut state = 129u32;
        for i in 0..13_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let (who, what) = match state >> 30 {
                0 => ("上海", "Check the file and confirm delivery."),
                1 => ("合肥", "I left a note in the office. 😀"),
                2 => ("苏州", "Review official traffic figures."),
                _ => ("南京", "The figures differ by about ten percent."),
            };
            write!(
                body,
                "第{i}条，来自{who}。 {what} 下一次会议之前，请核对材料并标出问题。 ID: {state} "
            )
            .unwrap();
        }
        let mut t = sample(&body, 14.5, false);
        t.spans[0].style.font_family = Some(nsh_core::FontFamily::new("system-ui"));
        oracle(&engine, &t, 586., true);
        body.push('X');
        body.push_str(&"汉".repeat(82_433));
        let p = engine.prepare(&sample(&body, 14.5, false));
        assert!(p.long_ltr);
        assert!(window_end(&p.text, 0).is_some());
        assert!(!possible_tail(&p.text));
        assert!(plan(&engine, &p, 586.).is_none());
    }

    fn oracle(engine: &DWriteTextEngine, t: &AttributedText, width: f32, require_join: bool) {
        let run = |windowed: bool| {
            let start = Instant::now();
            let mut p = engine.prepare(t);
            assert_eq!(p.long_ltr, p.text.len() >= MIN);
            p.long_ltr &= windowed;
            let size = engine.measure(&p, Some(px(width)));
            let measured = start.elapsed();
            let layout = engine.layout(&p, size);
            let elapsed = start.elapsed();
            let lines = p.lines.take();
            eprintln!(
                "LONG nowrap={} units={} width={width} windowed={} accepted={} lines={} measure_us={} elapsed_us={}",
                t.no_wrap,
                p.text.len(),
                windowed,
                p.windowed.borrow().is_some(),
                lines.len(),
                measured.as_micros(),
                elapsed.as_micros()
            );
            if require_join || !windowed {
                assert_eq!(windowed, p.windowed.borrow().is_some());
            }
            let joins = p.windowed.borrow().as_ref().map(|p| p.joins.clone());
            (size, layout, lines, joins)
        };
        let (new, layout, a, joins) = run(true);
        let (reference, whole, b, _) = run(false);
        assert_eq!(new, reference);
        assert!(a == b);
        let left = layout.downcast::<WinLayout>().unwrap();
        let right = whole.downcast::<WinLayout>().unwrap();
        assert_eq!(left.lines.len(), right.lines.len());
        for (a, b) in left.lines.iter().zip(&right.lines) {
            assert_eq!(a.info, b.info);
            assert_eq!(a.runs, b.runs);
        }
        assert_eq!(left.ink_radius, right.ink_radius);
        assert_eq!(left.runs.len(), right.runs.len());
        for (a, b) in left.runs.iter().zip(&right.runs) {
            assert_eq!(a.font.face.0, b.font.face.0);
            assert_eq!(a.font.size, b.font.size);
            assert_eq!(
                (a.x, a.baseline, a.bidi, a.sign),
                (b.x, b.baseline, b.bidi, b.sign)
            );
            assert_eq!(a.glyphs, b.glyphs);
            assert_eq!(a.advances, b.advances);
            assert_eq!(a.offsets, b.offsets);
            assert_eq!(a.indices, b.indices);
            assert_eq!(a.layers.is_some(), b.layers.is_some());
            let (a, b) = (
                a.layers.as_deref().unwrap_or_default(),
                b.layers.as_deref().unwrap_or_default(),
            );
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                assert_eq!(a.face.0, b.face.0);
                assert_eq!((a.dx, a.dy, a.size, a.color), (b.dx, b.dy, b.size, b.color));
                assert_eq!(a.glyphs, b.glyphs);
                assert_eq!(a.advances, b.advances);
                assert_eq!(a.offsets, b.offsets);
            }
        }
        let end = left.lines.last().unwrap().info.end;
        let joins = joins.unwrap_or_default();
        if require_join {
            assert!(!joins.is_empty());
        }
        eprintln!("LONG checked_joins={}", joins.len());
        let controls = [0, 1, 28, 29, 32_760, 32_768, end / 2, end - 1, end];
        for at in controls
            .into_iter()
            .chain(joins.into_iter().flat_map(|i| [i - 1, i, i + 1]))
        {
            for affinity in [Affinity::Upstream, Affinity::Downstream] {
                let pos = TextPosition::new(at, affinity);
                let rect = engine.caret_rect(&layout, pos);
                assert_eq!(rect, engine.caret_rect(&whole, pos));
                if let Some(r) = rect {
                    assert_eq!(
                        engine.hit_test(&layout, r.origin),
                        engine.hit_test(&whole, r.origin)
                    );
                }
            }
            let range = at.saturating_sub(2)..(at + 5).min(end);
            let (mut a, mut b) = (Vec::new(), Vec::new());
            engine.range_rects(&layout, range.clone(), &mut a);
            engine.range_rects(&whole, range, &mut b);
            assert_eq!(a, b);
        }
    }

    #[test]
    #[ignore = "opt-in side-by-side native DirectWrite and windowed geometry"]
    fn compare_complete_long_layouts() {
        let engine = DWriteTextEngine::default();
        let mut text = format!("中文 English 😀 | 0123456789 {}  ", "x".repeat(24)).repeat(20_000);
        text.truncate(text.len() - 2);
        let mut body = sample(&text, 14.5, false);
        body.spans[0].style.font_family = Some(nsh_core::FontFamily::new("system-ui"));
        oracle(&engine, &body, 586., true);
        oracle(&engine, &sample(&text, 16., false), 586., true);
        text.insert(34, 'X');
        let mut body = sample(&text, 14.5, false);
        body.spans[0].style.font_family = Some(nsh_core::FontFamily::new("system-ui"));
        oracle(&engine, &body, 586., true);
        oracle(&engine, &sample(&text, 16., false), 586., true);
        oracle(&engine, &sample(&text, 17., false), 618., true);
        // Fractional size and width, trailing spaces, a different mixture
        // and word lengths. The font-dependent breaks may not include a
        // safe seam, so compare the complete fallback in that case too.
        let another = "English 中文 上海 abc23 12345678 汉 字   ".repeat(8_500);
        oracle(&engine, &sample(&another, 19.5, false), 721.25, false);
        oracle(
            &engine,
            &sample(&another.repeat(3), 19.5, false),
            721.25,
            true,
        );
        eprintln!("CASE tail");
        let suffix = format!("{text}X{}", "汉".repeat(82_433));
        oracle(&engine, &sample(&suffix, 14.5, false), 586., false);
        eprintln!("CASE evolving");
        let mut varying = String::new();
        for i in 0..20_000 {
            use std::fmt::Write;
            write!(varying, "中文 English 😀 | {i:010} {}  ", "x".repeat(24)).unwrap();
        }
        oracle(&engine, &sample(&varying, 14.5, false), 586., false);
        let para = "清晨，江边起了雾。 Last night, I left my notebook on the desk. 我在窗边写下今天的日程：沿江走一段，回家整理照片，再给朋友写信。 At noon I will take the train and call home. ";
        for (id, signature, n, expect) in [
            ("brief", "", 3000, false),
            ("plain", "", 9000, true),
            ("briefSmile", "😀 ", 3000, false),
            ("smile", "😀 ", 9000, true),
            (
                "denseSmile",
                "今天开心 😀 去公园！ 😀 一起散步 😀 ",
                9000,
                true,
            ),
        ] {
            eprintln!("CASE {id}");
            let body = format!("{para}{signature}").repeat(n);
            let mut t = sample(&body, 14.5, false);
            t.spans[0].style.font_family = Some(nsh_core::FontFamily::new("system-ui"));
            oracle(&engine, &t, 586., expect);
        }
        let han = "长江流域风景宜人，春季最适合出门游玩。 早晨我们在河边喝了杯咖啡，便沿着林间小道去车站。 ".repeat(21000);
        oracle(&engine, &sample(&han, 14.5, false), 586., false);
    }
}
