use super::*;
use std::collections::VecDeque;

const CHEVRON_RIGHT: &str = "M10 6l6 6-6 6";

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Row {
    Document(u64),
    Settings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    Document(u64),
    Secondary(u64),
    Settings,
}

impl Target {
    fn lock_key(self) -> Row {
        match self {
            Self::Document(id) | Self::Secondary(id) => Row::Document(id),
            Self::Settings => Row::Settings,
        }
    }
}

struct CloseBatch {
    current: Target,
    remaining: VecDeque<Target>,
}

pub(super) struct State {
    order: Signal<Vec<Row>>,
    locked: Signal<Vec<Row>>,
    batch: RefCell<Option<CloseBatch>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            order: signal(Vec::new()),
            locked: signal(Vec::new()),
            batch: RefCell::new(None),
        }
    }

    pub(super) fn locked(&self, tab: Target) -> bool {
        self.locked.with(|keys| keys.contains(&tab.lock_key()))
    }

    fn toggle_lock(&self, tab: Target) {
        let key = tab.lock_key();
        self.locked.update(|keys| {
            if let Some(index) = keys.iter().position(|other| *other == key) {
                keys.remove(index);
            } else {
                keys.push(key);
            }
        });
    }
}

fn live_pair(shell: &Shell) -> Option<(u64, u64)> {
    if shell.is_bookshelf() {
        shell
            .shelf_pair
            .get()
            .map(|pair| (pair.primary, pair.secondary))
    } else {
        shell
            .visible_split()
            .map(|doc| (shell.active.get(), doc.id))
    }
}

fn keep_order(saved: &[Row], live: &[Row]) -> Vec<Row> {
    let mut out = Vec::with_capacity(live.len());
    out.extend(saved.iter().copied().filter(|row| live.contains(row)));
    for row in live {
        if !out.contains(row) {
            out.push(*row);
        }
    }
    out
}

pub(super) fn rows(shell: &Shell) -> Vec<Row> {
    let pair = live_pair(shell);
    let mut keys = shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| !pair.is_some_and(|(first, second)| first != second && doc.id == second))
            .map(|doc| Row::Document(doc.id))
            .collect::<Vec<_>>()
    });
    if shell.settings_tab.get() != SettingsTab::Closed {
        keys.push(Row::Settings);
    }
    shell
        .tab_actions
        .order
        .with(|saved| keep_order(saved, &keys))
}

pub(super) fn visual_row(shell: &Shell, target: Target) -> Row {
    match target {
        Target::Secondary(id) => live_pair(shell)
            .filter(|(_, second)| *second == id)
            .map_or(Row::Document(id), |(first, _)| Row::Document(first)),
        _ => target.lock_key(),
    }
}

pub(super) fn targets(shell: &Shell) -> Vec<Target> {
    let pair = live_pair(shell);
    let mut targets = Vec::new();
    for row in rows(shell) {
        match row {
            Row::Document(id) => {
                targets.push(Target::Document(id));
                if let Some((first, second)) = pair
                    && id == first
                {
                    targets.push(Target::Secondary(second));
                }
            }
            Row::Settings => targets.push(Target::Settings),
        }
    }
    targets
}

pub(super) fn exists(shell: &Shell, target: Target) -> bool {
    match target {
        Target::Document(id) => shell.docs.with(|docs| docs.iter().any(|doc| doc.id == id)),
        Target::Secondary(id) => shell
            .split
            .with(|doc| doc.as_ref().is_some_and(|d| d.id == id)),
        Target::Settings => shell.settings_tab.get() != SettingsTab::Closed,
    }
}

pub(super) fn interactions_blocked(shell: &Shell) -> bool {
    shell.modal.get()
        || shell.handoff_pending.get()
        || shell.zen.get()
        || shell.panel.get() != ""
        || shell.panel_composing()
        || shell.current().is_some_and(|doc| doc.gate.busy())
}

pub(super) fn step(shell: &Rc<Shell>, forward: bool) -> bool {
    if shell.modal.get()
        || shell.handoff_pending.get()
        || !shell.panel.with(String::is_empty)
        || shell.panel_composing()
        || shell.current().is_some_and(|doc| doc.gate.busy())
    {
        return false;
    }
    let current = if shell.settings_active() {
        Target::Settings
    } else if let Some(doc) = shell.visible_split().filter(|_| shell.second_active.get()) {
        Target::Secondary(doc.id)
    } else {
        Target::Document(shell.active.get())
    };
    let mut list = targets(shell);
    if shell.zen.get() {
        list.retain(|target| *target != Target::Settings);
    }
    let Some(next) = cycle(&list, current, forward) else {
        return false;
    };
    activate(shell, next);
    true
}

fn cycle(list: &[Target], current: Target, forward: bool) -> Option<Target> {
    if list.is_empty() {
        return None;
    }
    let index = list.iter().position(|item| *item == current);
    let next = match (index, forward) {
        (Some(index), true) => (index + 1) % list.len(),
        (Some(index), false) => (index + list.len() - 1) % list.len(),
        (None, true) => 0,
        (None, false) => list.len() - 1,
    };
    Some(list[next])
}

fn activate(shell: &Rc<Shell>, target: Target) {
    match target {
        Target::Settings => shell.show_settings(),
        Target::Document(id) => {
            if shell.is_bookshelf()
                && shell
                    .shelf_pair
                    .get()
                    .is_some_and(|pair| pair.primary == id)
            {
                shell.activate_shelf_pair(id, false);
            } else {
                shell.activate_primary(id);
                shell.restore_editor_focus();
            }
        }
        Target::Secondary(id) => {
            if let Some((first, second)) = live_pair(shell)
                && id == second
            {
                if shell.is_bookshelf() {
                    shell.activate_shelf_pair(first, true);
                } else {
                    shell.focus_group(2);
                    shell.restore_editor_focus();
                }
            }
        }
    }
}

pub(super) fn move_before(shell: &Shell, tab: Target, before: Option<Row>) {
    let row = visual_row(shell, tab);
    let mut current = rows(shell);
    if reorder(&mut current, row, before) {
        shell.tab_actions.order.set(current);
    }
}

fn reorder(rows: &mut Vec<Row>, row: Row, before: Option<Row>) -> bool {
    if before == Some(row) {
        return false;
    }
    let Some(from) = rows.iter().position(|item| *item == row) else {
        return false;
    };
    let to = if let Some(before) = before {
        let Some(index) = rows.iter().position(|item| *item == before) else {
            return false;
        };
        index
    } else {
        rows.len()
    };
    let to = if to > from { to - 1 } else { to };
    if from == to {
        return false;
    }
    let row = rows.remove(from);
    rows.insert(to, row);
    true
}

pub(super) fn request_close(shell: &Rc<Shell>, target: Target) {
    if !shell.handoff_pending.get() && exists(shell, target) && !shell.tab_actions.locked(target) {
        shell.request_close_target(target);
    } else {
        close_finished(shell, target, false);
    }
}

fn bulk_close(shell: &Rc<Shell>, keep: Option<Target>) {
    if interactions_blocked(shell) || shell.tab_actions.batch.borrow().is_some() {
        return;
    }
    let pair = live_pair(shell);
    let mut remaining: VecDeque<_> = targets(shell)
        .into_iter()
        .rev()
        .flat_map(|target| {
            // Collapsing the second pane retains its distinct document as
            // an ordinary tab. A bulk close must still close that tab via
            // its usual dirty confirmation.
            let retained_tab = match target {
                Target::Secondary(id)
                    if pair.is_some_and(|(first, second)| first != second && second == id) =>
                {
                    Some(Target::Document(id))
                }
                _ => None,
            };
            [Some(target), retained_tab].into_iter().flatten()
        })
        .filter(|target| {
            !keep.is_some_and(|keep| target.lock_key() == keep.lock_key())
                && !shell.tab_actions.locked(*target)
        })
        .collect();
    if let Some(current) = remaining.pop_front() {
        shell
            .tab_actions
            .batch
            .replace(Some(CloseBatch { current, remaining }));
        request_close(shell, current);
    }
}

pub(super) fn close_finished(shell: &Rc<Shell>, target: Target, closed: bool) {
    let Some(mut batch) = shell
        .tab_actions
        .batch
        .borrow_mut()
        .take_if(|batch| batch.current == target)
    else {
        return;
    };
    if !closed {
        return;
    }
    if let Some(current) = batch.remaining.pop_front() {
        batch.current = current;
        shell.tab_actions.batch.replace(Some(batch));
        let shell = shell.clone();
        let owner = shell.owner;
        owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if shell
                    .tab_actions
                    .batch
                    .borrow()
                    .as_ref()
                    .is_some_and(|batch| batch.current == current)
                {
                    if exists(&shell, current) && !shell.tab_actions.locked(current) {
                        request_close(&shell, current);
                    } else {
                        close_finished(&shell, current, true);
                    }
                }
            });
        });
    }
}

pub(super) fn cancel_close(shell: &Shell) -> bool {
    shell.tab_actions.batch.borrow_mut().take().is_some()
}

fn item(
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    nsh_base::menu_item()
        .h(px(27.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(label)
        .disabled(disabled)
        .child(text(label).text_size(px(12.0)))
        .on_select(move |_: &()| run())
}

fn menu(shell: Rc<Shell>, target: Target) -> View {
    let lock_state = shell.clone();
    let lock = shell.clone();
    let doc = shell.clone();
    let split_right = shell.clone();
    let lower = shell.clone();
    let split_down = shell.clone();
    let closable = shell.clone();
    let close = shell.clone();
    let others = shell.clone();
    local_glass_surface(px(12.0))
        .p(px(5.0))
        .child(dynamic(move || {
            let shell = lock.clone();
            item(
                if lock_state.tab_actions.locked(target) {
                    "解锁标签页"
                } else {
                    "锁定标签页"
                },
                || false,
                move || {
                    if exists(&shell, target) {
                        shell.tab_actions.toggle_lock(target);
                    }
                },
            )
        }))
        .child(item(
            "左右拆分",
            move || !split_available(&doc, target),
            move || {
                split_right.request_tab_split(target, tab_drag::Edge::Right);
            },
        ))
        .child(item(
            "上下拆分",
            move || !split_available(&lower, target),
            move || {
                split_down.request_tab_split(target, tab_drag::Edge::Bottom);
            },
        ))
        .child(
            nsh_base::menu_separator()
                .h(px(1.0))
                .my(px(4.0))
                .bg(divider),
        )
        .child(item(
            "关闭标签页",
            move || closable.tab_actions.locked(target),
            move || request_close(&close, target),
        ))
        .child(
            nsh_base::submenu()
                .offset(px(4.0))
                .popup_class("w-[162px] rounded-xl")
                .trigger(
                    view()
                        .h(px(27.0))
                        .px(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .rounded(px(6.0))
                        .label("关闭")
                        .app_class(CONTROL_STATES)
                        .child(text("关闭").text_size(px(12.0)))
                        .child(shell_glyph(CHEVRON_RIGHT, 10.0)),
                )
                .child(item(
                    "关闭其他标签页",
                    || false,
                    move || bulk_close(&others, Some(target)),
                ))
                .child(item(
                    "关闭全部标签页",
                    || false,
                    move || bulk_close(&shell, None),
                )),
        )
}

pub(super) fn split_available(shell: &Shell, target: Target) -> bool {
    if shell.split.get().is_some()
        || shell.settings_pane.get().is_some()
        || interactions_blocked(shell)
        || !shell
            .primary()
            .is_some_and(|doc| doc.editable_body_ready() && !doc.gate.busy())
    {
        return false;
    }
    let supports_split = |doc: &Rc<Document>| doc.editable_body_ready() && !doc.gate.busy();
    match target {
        Target::Document(id) => shell.docs.with(|docs| {
            docs.iter()
                .find(|doc| doc.id == id)
                .is_some_and(supports_split)
        }),
        Target::Settings => exists(shell, target),
        Target::Secondary(_) => false,
    }
}

pub(super) fn decorate(shell: Rc<Shell>, target: Target, trigger: View) -> impl IntoElement {
    let disabled = shell.clone();
    let trigger = tab_drag::decorate(shell.clone(), target, trigger);
    nsh_base::context_menu()
        .margin(px(5.0))
        .popup_class("w-[156px] rounded-xl")
        .disabled(move || interactions_blocked(&disabled))
        .trigger(trigger)
        .child(dynamic(move || menu(shell.clone(), target)))
}

pub(super) fn lock_badge() -> View {
    view()
        .w(px(24.0))
        .h(px(24.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .role(AccessibilityRole::Text)
        .label("标签已锁定")
        .text_color(secondary_foreground)
        .child(shell_glyph("M6 11h12v9H6zM9 11V8a3 3 0 0 1 6 0v3", 12.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_settings_and_pair_use_the_same_visual_cycle_as_the_tabs() {
        let first = Target::Document(1);
        let second = Target::Secondary(1);
        let other = Target::Document(2);
        let list = [first, second, Target::Settings, other];
        assert_eq!(cycle(&list, first, true), Some(second));
        assert_eq!(cycle(&list, second, true), Some(Target::Settings));
        assert_eq!(cycle(&list, other, true), Some(first));
        assert_eq!(cycle(&list, first, false), Some(other));
        assert_eq!(first.lock_key(), second.lock_key());
        assert_ne!(other.lock_key(), second.lock_key());
    }

    #[test]
    fn reorder_preserves_open_documents_and_insertions_after_settings() {
        let (a, b, c, d) = (
            Row::Document(1),
            Row::Document(2),
            Row::Document(3),
            Row::Document(4),
        );
        let mut rows = vec![a, b, c, Row::Settings];
        assert!(reorder(&mut rows, Row::Settings, Some(b)));
        assert_eq!(rows, [a, Row::Settings, b, c]);
        assert!(!reorder(&mut rows, b, Some(c)));
        assert!(reorder(&mut rows, a, None));
        assert_eq!(rows, [Row::Settings, b, c, a]);
        assert_eq!(
            keep_order(&rows, &[a, d, c, Row::Settings]),
            [Row::Settings, c, a, d]
        );
    }
}
