use super::*;
use crate::editor_owner::SearchScope;
use markdown::{ParseOptions, mdast};
use proc_macro2::{TokenStream, TokenTree};
use std::{collections::BTreeSet, ops::Range, time::Duration};
use syn::visit::Visit;

const MAX_BYTES: usize = 256 * 1024;
const MAX_ITEMS: usize = 512;
const RUST_MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    Markdown,
    Rust,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    title: String,
    span: Range<usize>,
    content: usize,
    level: u8,
    parent: Option<usize>,
    depth: usize,
    branch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outline {
    Loading,
    Unsupported,
    Limited,
    Unavailable,
    Ready(u64, Vec<Entry>, bool),
}

fn walk(root: &mdast::Node, mut visit: impl FnMut(&mdast::Node) -> bool) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !visit(node) {
            break;
        }
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
}

fn heading_text(heading: &mdast::Heading, source: &str) -> (String, Option<usize>) {
    let mut title = String::new();
    let mut first = None;
    for child in &heading.children {
        walk(child, |node| {
            let (label, skip) = match node {
                mdast::Node::Text(node) => (node.value.as_str(), 0),
                mdast::Node::InlineCode(node) => {
                    let start = node.position.as_ref().map(|p| p.start.offset);
                    let skip = start
                        .and_then(|start| source.get(start..))
                        .map_or(0, |raw| raw.bytes().take_while(|&ch| ch == b'`').count());
                    (node.value.as_str(), skip)
                }
                mdast::Node::Image(node) => (node.alt.as_str(), 0),
                mdast::Node::Break(_) => (" ", 0),
                _ => return true,
            };
            if first.is_none() && !label.trim().is_empty() {
                first = node.position().map(|position| position.start.offset + skip);
            }
            title.push_str(label);
            true
        });
    }
    let caption = title
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (caption, first)
}

fn rust_outline(source: &str) -> Result<(Vec<Entry>, bool), Outline> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let text = if text
        .strip_prefix("#!")
        .is_some_and(|rest| !rest.trim_start().starts_with('['))
    {
        text.get(text.find('\n').unwrap_or(text.len())..)
            .ok_or(Outline::Unavailable)?
    } else {
        text
    };
    let base = source.len() - text.len();
    let tokens: TokenStream = text.parse().map_err(|_| Outline::Unavailable)?;
    let mut frames = vec![tokens.clone().into_iter()];
    let mut count = 0;
    let mut prefix = 0;
    while let Some(frame) = frames.last_mut() {
        if let Some(token) = frame.next() {
            count += 1;
            if matches!(&token, TokenTree::Punct(p) if matches!(p.as_char(), '*' | '&' | '!' | '-' | '+'))
            {
                prefix += 1;
            } else {
                prefix = 0;
            }
            if count > 16_384 || prefix >= 64 || frames.len() >= 64 {
                return Err(Outline::Limited);
            }
            if let TokenTree::Group(group) = token {
                frames.push(group.stream().into_iter());
            }
        } else {
            frames.pop();
        }
    }
    let file: syn::File = syn::parse2(tokens).map_err(|_| Outline::Unavailable)?;
    #[derive(Default)]
    struct Functions {
        entries: Vec<Entry>,
        truncated: bool,
        base: usize,
    }
    impl Functions {
        fn record(&mut self, signature: &syn::Signature, body: &syn::Block) {
            if self.entries.len() >= MAX_ITEMS {
                self.truncated = true;
                return;
            }
            let start = signature.fn_token.span.byte_range().start + self.base;
            let end = body.brace_token.span.close().byte_range().end + self.base;
            self.entries.push(Entry {
                title: signature.ident.to_string(),
                content: signature.ident.span().byte_range().start + self.base,
                span: start..end,
                level: 0,
                parent: None,
                depth: 0,
                branch: false,
            });
        }
    }
    impl<'ast> Visit<'ast> for Functions {
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
            self.record(&item.sig, &item.block);
            syn::visit::visit_item_fn(self, item);
        }
        fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
            self.record(&item.sig, &item.block);
            syn::visit::visit_impl_item_fn(self, item);
        }
    }
    let mut result = Functions {
        base,
        ..Functions::default()
    };
    result.visit_file(&file);
    Ok((result.entries, result.truncated))
}

impl Language {
    fn max_bytes(self) -> usize {
        match self {
            Self::Markdown => MAX_BYTES,
            Self::Rust => RUST_MAX_BYTES,
        }
    }
}

fn extract(language: Language, source: &str) -> Result<(Vec<Entry>, bool), Outline> {
    if source.len() > language.max_bytes() {
        return Err(Outline::Limited);
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut truncated = false;
    match language {
        Language::Markdown => {
            let mut options = ParseOptions::gfm();
            options.constructs.frontmatter = true;
            options.constructs.math_flow = true;
            let ast = markdown::to_mdast(source, &options).map_err(|_| Outline::Unavailable)?;
            let mut ancestors = Vec::<(u8, usize)>::new();
            walk(&ast, |node| {
                let mdast::Node::Heading(heading) = node else {
                    return true;
                };
                let Some(pos) = &heading.position else {
                    return true;
                };
                if entries.len() >= MAX_ITEMS {
                    truncated = true;
                    return false;
                }
                let (title, first) = heading_text(heading, source);
                while ancestors
                    .last()
                    .is_some_and(|(level, _)| *level >= heading.depth)
                {
                    ancestors.pop();
                }
                let parent = ancestors.last().map(|(_, index)| *index);
                if let Some(index) = parent {
                    entries[index].branch = true;
                }
                let span = pos.start.offset..pos.end.offset;
                let content = first.unwrap_or(span.start);
                ancestors.push((heading.depth, entries.len()));
                entries.push(Entry {
                    title,
                    span,
                    content,
                    level: heading.depth,
                    parent,
                    depth: ancestors.len() - 1,
                    branch: false,
                });
                true
            });
        }
        Language::Rust => return rust_outline(source),
    }
    Ok((entries, truncated))
}

pub(super) fn panel(shell: Rc<Shell>) -> impl IntoElement {
    let focus = InitialFocus::capture(&shell);
    view()
        .flex_1()
        .min_h(px(0.0))
        .role(AccessibilityRole::Group)
        .label("文档大纲")
        .child(dynamic(move || {
            shell.current().map_or_else(
                || description("打开文档查看大纲。").into_element(),
                |doc| document_outline(shell.clone(), doc, focus.clone()).into_element(),
            )
        }))
}

fn description(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(font_size("meta")))
        .text_color(secondary_foreground)
        .px(px(10.0))
        .py(px(5.0))
}

struct InitialFocus {
    epoch: u64,
    pending: Cell<bool>,
    receiver: Cell<Option<Option<nsh_platform_windows::TextMenuTarget>>>,
}

impl InitialFocus {
    fn capture(shell: &Rc<Shell>) -> Rc<Self> {
        let focus = Rc::new(Self {
            epoch: shell.goto_line.focus_epoch(),
            pending: Cell::new(window_metrics::sidebar_is_drawer(shell.content_width())),
            receiver: Cell::new(None),
        });
        if focus.pending.get() {
            let saved = focus.clone();
            let host = shell.draft_dialog_host;
            spawn(async move {
                let _ = next_frame().await;
                let target = if let Some(host) = host.node() {
                    run_on_main_thread(move || nsh_platform_windows::focused_text_menu_target(host))
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                saved.receiver.set(Some(target));
            });
        }
        focus
    }

    fn focus_first(
        self: &Rc<Self>,
        shell: &Rc<Shell>,
        document: &Rc<Document>,
        controls: Rc<Vec<ElementRef>>,
        active: Memo<Option<usize>>,
    ) {
        if !self.pending.get() {
            return;
        }
        let initial = self.clone();
        let weak = Rc::downgrade(shell);
        let document = Rc::downgrade(document);
        let second = shell.second_active.get();
        shell.owner.run(|| {
            spawn(async move {
                for _ in 0..3 {
                    let _ = next_frame().await;
                    let Some((shell, doc)) = weak.upgrade().zip(document.upgrade()) else {
                        return;
                    };
                    let still_waiting = || {
                        initial.pending.get()
                            && shell.goto_line.focus_epoch() == initial.epoch
                            && shell.panel.with(|panel| panel == "outline")
                            && shell.second_active.get() == second
                            && shell
                                .current()
                                .is_some_and(|current| Rc::ptr_eq(&current, &doc))
                            && !shell.modal.get()
                    };
                    if !still_waiting() {
                        return;
                    }
                    let Some(expected) = initial.receiver.get() else {
                        continue;
                    };
                    let Some(control) = controls.get(active.get().unwrap_or(0)) else {
                        return;
                    };
                    if control.node().is_none() {
                        continue;
                    }
                    let same_receiver = if let Some(host) = shell.draft_dialog_host.node() {
                        run_on_main_thread(move || {
                            nsh_platform_windows::focused_text_menu_target(host) == expected
                        })
                        .await
                        .unwrap_or(false)
                    } else {
                        true
                    };
                    if same_receiver && still_waiting() {
                        initial.pending.set(false);
                        control.focus();
                    }
                    return;
                }
            });
        });
    }
}

struct ClosedBranch {
    level: u8,
    source: Rc<RefCell<SearchScope>>,
}

impl ClosedBranch {
    fn entry(&self, entries: &[Entry], revision: u64) -> Option<usize> {
        let ranges = self
            .source
            .borrow()
            .ranges(texzi_document::Revision(revision))
            .ok()?;
        let last_author_byte = ranges.first()?.end.checked_sub(1)?;
        entries.iter().position(|entry| {
            entry.branch && entry.level == self.level && entry.span.contains(&last_author_byte)
        })
    }
}

fn document_outline(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    focus: Rc<InitialFocus>,
) -> impl IntoElement {
    let target = doc.clone();
    let revision = computed(move || {
        let _ = target.source.has_selection();
        target
            .source
            .search_snapshot()
            .ok()
            .map(|(snap, _)| snap.revision.0)
    });
    let target = doc.clone();
    let outline = signal(Outline::Loading);
    let request_id = Rc::new(Cell::new(0_u64));
    effect(move || {
        let id = request_id.get().wrapping_add(1);
        request_id.set(id);
        let language = match target.source_language().map(|l| l.highlight_language) {
            Some("markdown") => Language::Markdown,
            Some("rust") => Language::Rust,
            _ => {
                outline.set(Outline::Unsupported);
                return;
            }
        };
        if target.large.is_some() {
            outline.set(Outline::Limited);
            return;
        }
        let Some(revision) = revision.get() else {
            outline.set(Outline::Unavailable);
            return;
        };
        let Ok((snapshot, _)) = target.source.search_snapshot() else {
            outline.set(Outline::Unavailable);
            return;
        };
        if snapshot.body.source().len_bytes() > language.max_bytes() {
            outline.set(Outline::Limited);
            return;
        }
        if !matches!(outline.get_untracked(), Outline::Ready(..)) {
            outline.set(Outline::Loading);
        }
        let text = snapshot.body.source().clone();
        let current = request_id.clone();
        spawn(async move {
            timer(Duration::from_millis(90)).await;
            if current.get() != id {
                return;
            }
            let result = blocking(move || extract(language, &text.to_string())).await;
            if current.get() == id {
                outline.set(match result {
                    Ok(Ok((entries, truncated))) => Outline::Ready(revision, entries, truncated),
                    Ok(Err(state)) => state,
                    Err(error) => {
                        log::warn!("文档大纲任务失败：{error}");
                        Outline::Unavailable
                    }
                });
            }
        });
    });
    let target = doc.clone();
    let active_byte = computed(move || {
        let native = target.gate.selection_view();
        native.track_selection();
        let state = native.snapshot().ok()?;
        state
            .selections
            .ranges
            .get(state.selections.primary)
            .map(|&(_, head)| head)
    });
    let branches = Rc::new(RefCell::new(Vec::<ClosedBranch>::new()));
    let pending = doc.pending_mode;
    let focus_scope = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    nsh_core::element::scroll()
        .element_ref(&focus_scope)
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || match outline.get() {
            Outline::Loading => description("正在生成大纲…").into_element(),
            Outline::Unsupported => {
                description("大纲当前支持 Markdown 标题和 Rust 函数。").into_element()
            }
            Outline::Limited => description("此文档超出大纲分析范围。").into_element(),
            Outline::Unavailable => description("暂时无法生成大纲。").into_element(),
            Outline::Ready(_, entries, _) if entries.is_empty() => {
                description("没有可显示的大纲条目。").into_element()
            }
            Outline::Ready(revision, entries, truncated) => outline_rows(
                shell.clone(),
                doc.clone(),
                revision,
                entries,
                active_byte,
                branches.clone(),
                focus.clone(),
                truncated,
            )
            .into_element(),
        }))
}

fn outline_rows(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    revision: u64,
    entries: Vec<Entry>,
    active_byte: Memo<Option<usize>>,
    branches: Rc<RefCell<Vec<ClosedBranch>>>,
    initial: Rc<InitialFocus>,
    truncated: bool,
) -> impl IntoElement {
    let collapsed = signal(
        branches
            .borrow()
            .iter()
            .filter_map(|branch| branch.entry(&entries, revision))
            .collect::<BTreeSet<_>>(),
    );
    let entries = Rc::new(entries);
    let tree = entries.clone();
    let active = computed(move || {
        let byte = active_byte.get()?;
        let index = active_entry(&tree, byte)?;
        Some(collapsed.with(|set| nearest_visible(&tree, index, set)))
    });
    let controls = Rc::new(
        (0..entries.len())
            .map(|_| element_ref())
            .collect::<Vec<_>>(),
    );
    let focused = signal(None::<usize>);
    let edit_tree = entries.clone();
    let native = doc.source.clone();
    let fold: Rc<dyn Fn(usize, bool)> = Rc::new(move |index, close| {
        if !native
            .search_snapshot()
            .is_ok_and(|(snapshot, _)| snapshot.revision.0 == revision)
        {
            return;
        }
        let mut branches = branches.borrow_mut();
        branches.retain(|mark| {
            mark.entry(&edit_tree, revision)
                .is_some_and(|marked| marked != index)
        });
        if close {
            let entry = &edit_tree[index];
            let start = entry
                .content
                .min(entry.span.end.saturating_sub(1))
                .max(entry.span.start);
            let Ok(source) = native.freeze_search_scope(&[(start, entry.span.end)]) else {
                return;
            };
            branches.push(ClosedBranch {
                level: entry.level,
                source,
            });
        }
        collapsed.set(
            branches
                .iter()
                .filter_map(|mark| mark.entry(&edit_tree, revision))
                .collect(),
        );
    });
    initial.focus_first(&shell, &doc, controls.clone(), active);
    let tree = entries.clone();
    let keys = controls.clone();
    let by_key = fold.clone();
    effect(move || {
        let Some(index) = focused.get() else { return };
        for key in ["up", "down", "left", "right"] {
            let entries = tree.clone();
            let controls = keys.clone();
            let fold = by_key.clone();
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| {
                    let target = match key {
                        "left"
                            if entries[index].branch
                                && !collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, true);
                            None
                        }
                        "left" => entries[index].parent,
                        "right"
                            if entries[index].branch
                                && collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, false);
                            None
                        }
                        "right" if entries[index].branch => Some(index + 1),
                        "up" => collapsed
                            .with(|set| (0..index).rev().find(|&i| visible(&entries, i, set))),
                        "down" => collapsed.with(|set| {
                            (index + 1..entries.len()).find(|&i| visible(&entries, i, set))
                        }),
                        _ => None,
                    };
                    if let Some(target) = target {
                        controls[target].focus();
                    }
                },
            );
        }
    });
    let rows = entries
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, entry)| {
            let tree = entries.clone();
            let shell = shell.clone();
            let doc = doc.clone();
            let control = controls[index];
            let fold = fold.clone();
            when(
                move || collapsed.with(|set| visible(&tree, index, set)),
                move || {
                    outline_row(
                        shell.clone(),
                        doc.clone(),
                        revision,
                        index,
                        entry.clone(),
                        active,
                        collapsed,
                        focused,
                        control,
                        fold.clone(),
                    )
                },
            )
        })
        .collect::<Vec<_>>();
    view()
        .px(px(5.0))
        .gap(px(2.0))
        .children(rows)
        .child(when(move || truncated, || description("仅显示前 512 项。")))
}

fn active_entry(entries: &[Entry], byte: usize) -> Option<usize> {
    if entries.first().is_some_and(|entry| entry.level == 0) {
        entries.iter().rposition(|entry| entry.span.contains(&byte))
    } else {
        entries
            .partition_point(|entry| entry.span.start <= byte)
            .checked_sub(1)
    }
}

fn visible(entries: &[Entry], index: usize, collapsed: &BTreeSet<usize>) -> bool {
    nearest_visible(entries, index, collapsed) == index
}

fn nearest_visible(entries: &[Entry], mut visible: usize, collapsed: &BTreeSet<usize>) -> usize {
    let index = visible;
    let mut parent = entries[index].parent;
    while let Some(index) = parent {
        if collapsed.contains(&index) {
            visible = index;
        }
        parent = entries[index].parent;
    }
    visible
}

fn outline_row(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    revision: u64,
    index: usize,
    entry: Entry,
    active: Memo<Option<usize>>,
    collapsed: Signal<BTreeSet<usize>>,
    focused: Signal<Option<usize>>,
    control: ElementRef,
    fold: Rc<dyn Fn(usize, bool)>,
) -> impl IntoElement {
    let level = if entry.level == 0 {
        "fn".to_owned()
    } else {
        format!("H{}", entry.level)
    };
    let title = if entry.title.is_empty() {
        "空标题".into()
    } else {
        entry.title.clone()
    };
    let name = format!("{level} {title}");
    let toggle_name = format!("折叠或展开 {title}");
    view()
        .flex_row()
        .items_center()
        .pl(px(2.0 + entry.depth.min(4) as f32 * 10.0))
        .style_when(
            move || active.get() == Some(index),
            |v| v.bg(|| color("pill-active")).rounded(px(6.0)),
        )
        .child(when(
            move || entry.branch,
            move || {
                let fold = fold.clone();
                view()
                    .role(AccessibilityRole::Button)
                    .label(toggle_name.clone())
                    .accessibility_state(move || nsh_core::AccessibilityState {
                        expanded: Some(collapsed.with(|set| !set.contains(&index))),
                        ..Default::default()
                    })
                    .w(px(23.0))
                    .h(px(27.0))
                    .items_center()
                    .justify_center()
                    .app_class(CONTROL_STATES)
                    .child(text(move || {
                        if collapsed.with(|set| set.contains(&index)) {
                            "›"
                        } else {
                            "⌄"
                        }
                    }))
                    .on_press(move |_: &()| {
                        fold(index, !collapsed.with(|set| set.contains(&index)));
                        control.focus();
                    })
            },
        ))
        .child(when(
            move || !entry.branch,
            || view().w(px(23.0)).flex_shrink_0(),
        ))
        .child(
            view()
                .role(AccessibilityRole::Button)
                .element_ref(&control)
                .label(name)
                .accessibility_state(move || nsh_core::AccessibilityState {
                    selected: active.get() == Some(index),
                    ..Default::default()
                })
                .flex_1()
                .min_w(px(0.0))
                .h(px(28.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(3.0))
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .child(
                    text(level)
                        .text_color(secondary_foreground)
                        .text_size(px(font_size("meta"))),
                )
                .child(
                    text(title)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail),
                )
                .on_focus(move |_: &()| focused.set(Some(index)))
                .on_blur(move |_: &()| {
                    if focused.get_untracked() == Some(index) {
                        focused.set(None);
                    }
                })
                .on_press(move |_: &()| {
                    jump(&shell, &doc, revision, &entry);
                }),
        )
}

fn jump(shell: &Rc<Shell>, doc: &Rc<Document>, revision: u64, entry: &Entry) {
    if !shell
        .current()
        .is_some_and(|current| Rc::ptr_eq(&current, doc))
        || doc.gate.busy()
    {
        return;
    }
    let byte = entry.content;
    let rich = doc.displayed_rich();
    let result = if rich {
        doc.gate
            .with_visible_projection(revision, |projection| {
                projection.nearest_rich_position(byte)
            })
            .flatten()
            .ok_or_else(|| "大纲条目当前没有可编辑位置。".to_owned())
            .and_then(|pos| doc.gate.find_rich_select(revision, pos..pos))
    } else {
        let byte = if entry.level == 0 {
            entry.content
        } else {
            entry.span.start
        };
        doc.source.find_select(revision, &[byte..byte])
    };
    if result.is_err() {
        shell.notice.set("大纲条目已变化或当前无法定位。".into());
        return;
    }
    let owner = shell.owner.clone();
    let second = shell.second_active.get();
    if window_metrics::sidebar_is_drawer(shell.content_width()) {
        shell.close_panel();
    } else {
        shell.focus_active_page();
    }
    let doc = doc.clone();
    let shell = Rc::downgrade(shell);
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if !shell.upgrade().is_some_and(|shell| {
                shell.second_active.get() == second
                    && !shell.modal.get()
                    && shell
                        .current()
                        .is_some_and(|current| Rc::ptr_eq(&current, &doc))
            }) || doc.displayed_rich() != rich
            {
                return;
            }
            if rich {
                if let Some(api) = doc.rich_reference.api::<RichEditorApi>() {
                    api.reveal_primary_caret(None);
                }
            } else if let Some(api) = doc.reference.api::<EditorApi>() {
                api.reveal_primary_caret(None);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_outline_uses_ast_headings_and_source_offsets() {
        let input = "---\ntitle: note\n---\n\n# 同名\n\n### *内层*\n\n```md\n# 不是标题\n```\n\n同名\n====\n\n###### 第六级\n";
        let (entries, truncated) = extract(Language::Markdown, input).unwrap();
        assert!(!truncated);
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.level, e.title.as_str(), e.parent))
                .collect::<Vec<_>>(),
            [
                (1, "同名", None),
                (3, "内层", Some(0)),
                (1, "同名", None),
                (6, "第六级", Some(2))
            ]
        );
        assert_eq!(&input[entries[1].content..][.."内层".len()], "内层");
        assert_ne!(entries[0].span.start, entries[2].span.start);
    }

    #[test]
    fn rust_outline_ignores_literal_and_comment_lookalikes() {
        let input = "/* outer /* fn nested() {} */ fn fake() {} */\nfn 字() {}\nconst TXT: &str = r#\"fn phantom() {}\"#;\nimpl Ty { fn method(&self) {} }";
        let (entries, _) = extract(Language::Rust, input).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|e| (&e.title[..], e.content))
                .collect::<Vec<_>>(),
            [
                ("字", input.find("字").unwrap()),
                ("method", input.find("method").unwrap())
            ]
        );
        assert_eq!(&input[entries[1].span.clone()], "fn method(&self) {}");
        assert!(matches!(
            extract(Language::Rust, "fn missing("),
            Err(Outline::Unavailable)
        ));
    }

    #[test]
    fn collapsed_outline_branch_tracks_real_source_receipts_before_it() {
        use nsh_base::editor::{ExternalEditKind, ExternalSelections};

        let runtime = nsh_core::element::Runtime::default();
        let _enter = runtime.enter();
        let old = "# A\n\n# B\n\n### 子标题\n";
        let (entries, _) = extract(Language::Markdown, old).unwrap();
        let branch = &entries[1];
        let source = NativeView::fixture(old);
        let mark = ClosedBranch {
            level: branch.level,
            source: source
                .freeze_search_scope(&[(branch.content, branch.span.end)])
                .unwrap(),
        };
        let before = source.snapshot().unwrap();
        assert_eq!(mark.entry(&entries, before.revision), Some(1));
        let insert = branch.span.start;
        let after = source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(insert..insert, "# New\n\n".into())],
                ExternalSelections {
                    ranges: vec![(0, 0)],
                    primary: 0,
                },
                ExternalEditKind::Other,
            )
            .unwrap()
            .snapshot;
        let (entries, _) = extract(Language::Markdown, &after.rope.to_string()).unwrap();
        let index = mark.entry(&entries, after.revision).unwrap();
        assert_eq!(entries[index].title, "B");
        assert_eq!(index, 2);
        assert_eq!(
            nearest_visible(&entries, 3, &BTreeSet::from([index])),
            index
        );
    }

    #[test]
    fn setext_captions_keep_distinct_suffixes_and_rust_tracks_the_innermost_scope() {
        let markdown = "同名\r\n第一段尾\n====\r\n\r\n同名\n第二段尾\r\n====";
        let (headings, _) = extract(Language::Markdown, markdown).unwrap();
        assert_eq!(
            headings
                .iter()
                .map(|entry| &entry.title[..])
                .collect::<Vec<_>>(),
            ["同名 第一段尾", "同名 第二段尾"]
        );
        assert_eq!(
            &markdown[headings[1].span.clone()],
            "同名\n第二段尾\r\n===="
        );

        let rust = "fn 外层() {\r\n    fn 里面() { let here = 0; }\n    let after = 1;\r\n}\n";
        let (functions, _) = extract(Language::Rust, rust).unwrap();
        assert_eq!(
            active_entry(&functions, rust.find("here").unwrap()),
            Some(1)
        );
        assert_eq!(
            active_entry(&functions, rust.find("after").unwrap()),
            Some(0)
        );
        assert_eq!(active_entry(&functions, rust.len()), None);
    }
}
