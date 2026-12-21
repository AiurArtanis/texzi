use super::*;

const PAGE: usize = 80;
#[derive(Debug, PartialEq)]
struct Line {
    number: usize,
    jump: Range<usize>,
    gap: bool,
}

// Use the last covered byte, not the exclusive end. A matched LF belongs
// to its preceding line; an empty match at EOF may denote a final blank line.
fn lines(rope: &Rope, ranges: &[Range<usize>]) -> Vec<Line> {
    let mut rows = Vec::new();
    let mut previous = None;
    for r in ranges {
        let first = rope.byte_to_line(r.start);
        let last = rope.byte_to_line(if r.is_empty() { r.start } else { r.end - 1 });
        for n in first..=last {
            if previous == Some(n) {
                continue;
            }
            rows.push(Line {
                number: n + 1,
                jump: r.clone(),
                gap: previous.is_some_and(|p| n > p + 1) || previous.is_none() && n > 0,
            });
            previous = Some(n);
        }
    }
    rows
}

pub(super) fn chip(s: &Rc<Shell>, doc: &Rc<Document>) -> impl IntoElement + use<> {
    let on = s.find_panel.filtered;
    let shell = s.clone();
    let owner = doc.clone();
    let query = s.find_panel.query;
    let disabled = computed(move || {
        owner.displayed_rich() || !owner.editable_body_ready() || query.with(String::is_empty)
    });
    let label = crate::i18n::text("find.linesOnly");
    action(label)
        .w(px(
            if crate::i18n::current() == crate::i18n::Language::English {
                106.
            } else {
                78.
            },
        ))
        .h(px(21.))
        .rounded(px(10.))
        .disabled(move || disabled.get())
        .selected(move || on.get())
        .accessibility_hint(crate::i18n::text("find.linesHint"))
        .bg(move || {
            color(if on.get() {
                "selected-bg"
            } else {
                "paper-subtle"
            })
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(3.))
                .child(glyph("selection-filter", 13.))
                .child(text(label).text_size(px(11.))),
        )
        .on_press(move |_: &()| {
            if disabled.get() || shell.find_panel.editing() {
                return;
            }
            let enable = !on.get();
            on.set(enable);
            if enable {
                refresh(&shell, Intent::Count, false)
            } else {
                shell.find_panel.status.set(String::new())
            }
            shell.find_panel.query_input.focus();
        })
}

pub(super) fn projection(shell: Rc<Shell>, doc: Rc<Document>) -> impl IntoElement {
    let ready = shell.find_panel.index_ready;
    let page = signal(0usize);
    let marks = shell.find_panel.marks_rev;
    view()
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .bg(|| color("paper"))
        .p(px(6.))
        .child(dynamic(move || {
            let _ = marks.get();
            let panel = view().size_full().gap(px(4.));
            if !ready.get() {
                return panel.child(text(display_status(shell.find_panel.status.get())));
            }
            let Some(index) = shell.find_panel.index.borrow().clone() else {
                return panel;
            };
            let Some(Ok(ranges)) = &index.results.selected else {
                return panel.child(text(crate::i18n::text("find.linesLimit")));
            };
            let rope = index.subject.text.rope();
            let rows = lines(rope, ranges);
            if rows.is_empty() {
                return panel.child(text(crate::i18n::text("find.none")));
            }
            let maximum = (rows.len() - 1) / PAGE;
            let current = page.get().min(maximum);
            let summary = crate::i18n::format(
                "find.linesCount",
                &[("lines", &rows.len()), ("hits", &ranges.len())],
            );
            let pager = (maximum > 0).then(|| {
                view()
                    .flex_row()
                    .items_center()
                    .child(
                        action(crate::i18n::text("find.previous"))
                            .disabled(move || current == 0)
                            .child(text("‹"))
                            .on_press(move |_: &()| page.set(current.saturating_sub(1))),
                    )
                    .child(text(format!("{} / {}", current + 1, maximum + 1)))
                    .child(
                        action(crate::i18n::text("find.next"))
                            .disabled(move || current == maximum)
                            .child(text("›"))
                            .on_press(move |_: &()| page.set(current + 1)),
                    )
            });
            let generation = shell.find_panel.generation.get();
            let visible = rows.into_iter().skip(current * PAGE).take(PAGE).map(|row| {
                let start = rope.line_to_byte(row.number - 1);
                let line = rope.line(row.number - 1).to_string();
                result_row(shell.clone(), doc.clone(), generation, row, start, line)
            });
            panel
                .child(text(summary).text_size(px(12.)))
                .child(pager)
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.))
                        .child(view().gap(px(4.)).children(visible)),
                )
        }))
}

fn result_row(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    generation: u64,
    row: Line,
    start: usize,
    line: String,
) -> impl IntoElement {
    let end = start + line.len();
    let content = line.strip_suffix('\n').unwrap_or(&line).to_owned();
    let open = shell.clone();
    let target = doc.clone();
    let jump = view()
        .flex_1()
        .min_w(px(0.))
        .flex_row()
        .gap(px(6.))
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(format!("{}  {}", row.number, content))
        .child(
            text(row.number.to_string())
                .tabular_nums()
                .text_color(secondary_foreground),
        )
        .child(text(content).flex_1().min_w(px(0.)))
        .on_press(move |_: &()| {
            if !valid(&open, &target, generation) || !open.find_panel.filtered.get() {
                return;
            }
            if select(&open, &target, std::slice::from_ref(&row.jump)).is_ok() {
                open.find_panel.filtered.set(false);
                open.close_panel();
            }
        });
    let copy = action(crate::i18n::text("find.copyLine"))
        .child(glyph("copy", 13.))
        .on_press(move |_: &()| {
            if !shell.find_panel.filtered.get() || !valid(&shell, &doc, generation) {
                return;
            }
            let Ok((snap, _)) = doc.source.search_snapshot() else {
                return;
            };
            let Some(original) = snap.body.source_spelling(start..end) else {
                return;
            };
            let write = nsh_core::element::set_clipboard(original);
            let status = shell.find_panel.status;
            spawn(async move {
                if !matches!(write.await, nsh_core::element::ClipboardWrite::Written) {
                    status.try_set(crate::i18n::text("large.clipboardDidNotConfirmTheCopy").into());
                }
            });
        });
    view()
        .w_full()
        .gap(px(2.))
        .child(row.gap.then(|| {
            text("┄┄┄")
                .accessible(false)
                .text_color(secondary_foreground)
        }))
        .child(
            view()
                .flex_row()
                .gap(px(4.))
                .items_start()
                .child(jump)
                .child(copy),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching_lines_use_original_numbers_even_at_newlines_and_gaps() {
        let rope = Rope::from_str("aab\n空\n尾\nz\n");
        assert!(lines(&rope, &[]).is_empty());
        let end = rope.len_bytes();
        let rows = lines(&rope, &[0..1, 1..2, 3..4, 8..13, end..end]);
        assert_eq!(
            rows.iter().map(|r| (r.number, r.gap)).collect::<Vec<_>>(),
            [(1, false), (3, true), (4, false), (5, false)]
        );
        assert_eq!(rows[1].jump, 8..13);
    }
}
