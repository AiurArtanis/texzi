//! Preserve the subtree until closing is complete. Frame updates change only
//! the clipping box and glyphs, never the directory enumeration.
use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct Transition {
    path: PathBuf,
    open: bool,
    ticket: Rc<()>,
    value: f32,
}

fn sample(from: f32, open: bool, elapsed: f32) -> f32 {
    let t = (elapsed / if open { 220.0 } else { 190.0 }).clamp(0.0, 1.0);
    if open {
        1.0 - (1.0 - from) * (1.0 - t).powi(3)
    } else {
        from * (1.0 - t).powi(3)
    }
}

pub(super) fn toggle(shell: &Rc<Shell>, path: &Path) {
    let lanes = shell.folder_transitions;
    let expanded = shell.expanded;
    let open = !expanded.with_untracked(|paths| paths.iter().any(|p| p == path));
    let path = path.to_owned();
    let ticket = Rc::new(());
    let from = lanes.with_untracked(|items| {
        items
            .iter()
            .find(|m| m.path == path)
            .map_or(if open { 0.0 } else { 1.0 }, |m| m.value)
    });
    let instant = nsh_core::element::reduce_motion();
    lanes.update(|items| {
        items.retain(|m| m.path != path);
        if !instant {
            items.push(Transition {
                path: path.clone(),
                open,
                ticket: ticket.clone(),
                value: from,
            });
        }
    });
    expanded.update(|paths| {
        if open {
            paths.push(path.clone())
        } else {
            paths.retain(|p| p != &path)
        }
    });
    if instant {
        return;
    }
    let start = nsh_core::time::now();
    shell.owner.run(|| {
        spawn(async move {
            loop {
                let _ = next_frame().await;
                let now = nsh_core::time::now();
                let elapsed = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
                let Some(index) = lanes.with_untracked(|items| {
                    items.iter().position(|m| Rc::ptr_eq(&m.ticket, &ticket))
                }) else {
                    return;
                };
                let current = sample(from, open, elapsed);
                if elapsed >= if open { 220.0 } else { 190.0 } || nsh_core::element::reduce_motion()
                {
                    lanes.update(|items| {
                        items.remove(index);
                    });
                    if !open {
                        expanded.update(|_| {});
                    }
                    return;
                }
                lanes.update(|items| items[index].value = current);
            }
        })
    });
}

pub(super) fn retain_closing(shell: &Shell, expanded: &mut Vec<PathBuf>) {
    shell.folder_transitions.with_untracked(|items| {
        expanded.extend(items.iter().filter(|m| !m.open).map(|m| m.path.clone()))
    })
}

pub(super) fn progress(shell: &Shell, path: &Path) -> impl Fn() -> f32 + Clone + use<> {
    let open = shell
        .expanded
        .with_untracked(|items| items.iter().any(|p| p == path));
    let lanes = shell.folder_transitions;
    let key = lanes.with_untracked(|items| {
        items
            .iter()
            .find(|m| m.path == path)
            .map(|m| m.ticket.clone())
    });
    move || {
        if let Some(key) = &key
            && let Some(t) = lanes.with(|items| {
                items
                    .iter()
                    .find(|m| Rc::ptr_eq(&m.ticket, key))
                    .map(|m| m.value)
            })
        {
            return t;
        }
        if open { 1.0 } else { 0.0 }
    }
}

fn pitch(shelf: bool) -> f32 {
    if shelf {
        bookshelf::TREE_HEIGHT + bookshelf::TREE_GAP
    } else {
        28.0
    }
}

/// The selection indicator of the folder tree. It outlives the tree's rows,
/// which are made again when a folder opens or closes.
#[derive(Clone, Copy)]
pub(super) struct Selection {
    indicator: selection_motion::Indicator,
    selected: Stored<Option<PathKey>>,
    offset: Signal<f32>,
    height: Signal<f32>,
    /// The first row's place in the scrolled content.
    top: Signal<f32>,
}

type PathKey = Rc<Path>;

impl Selection {
    pub(super) fn new() -> Self {
        Self {
            indicator: selection_motion::Indicator::new(),
            selected: stored(None),
            offset: signal(0.0),
            height: signal(0.0),
            top: signal(0.0),
        }
    }

    /// There is no tree to select in.
    pub(super) fn clear(self) {
        nsh_core::element::after_render(move || {
            if self.selected.try_with(Option::take).is_some() {
                self.indicator.hide();
            }
        });
    }

    pub(super) fn viewport(self, list: Scroll) -> Scroll {
        list.on_layout(move |b: &Bounds<Points>| self.height.set(b.size.height.0))
            .on_scroll(move |e: &nsh_core::element::ScrollEvent| self.offset.set(e.offset.y.0))
    }

    /// The rows with the indicator over them.
    pub(super) fn list(
        self,
        shell: &Rc<Shell>,
        entries: &[TreeEntry],
        shelf: bool,
        render: &impl Fn(TreeEntry) -> AnyElement,
    ) -> View {
        let indicator = self.indicator(shell, entries, shelf);
        view()
            .relative()
            .on_layout(move |b: &Bounds<Points>| self.top.set(b.origin.y.0))
            .children(rows(shell, entries, shelf, render))
            .child(indicator)
    }

    /// Its place comes from the row's number, whether or not the row itself
    /// is mounted.
    fn indicator(self, shell: &Rc<Shell>, entries: &[TreeEntry], shelf: bool) -> View {
        const INSET: f32 = 4.0;
        let paths: Vec<PathKey> = entries
            .iter()
            .map(|entry| Rc::from(entry.path.as_path()))
            .collect();
        let depths: Vec<usize> = entries.iter().map(|entry| entry.depth).collect();
        let folding: Vec<_> = shell.folder_transitions.with_untracked(|items| {
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| items.iter().any(|m| m.path == entry.path))
                .map(|(i, entry)| (i, progress(shell, &entry.path)))
                .collect()
        });
        let selected = computed({
            let shell = shell.clone();
            move || {
                let current = shell.current()?.path.get()?;
                paths
                    .iter()
                    .position(|path| save_status::same_path(&current, path))
                    .map(|index| (index, paths[index].clone()))
            }
        });
        let pitch = pitch(shelf);
        let target = computed(move || {
            let (index, path) = selected.get()?;
            let folds: Vec<_> = folding.iter().map(|(i, open)| (*i, open())).collect();
            let (rows, shown) = place(&depths, &folds, index);
            let row = if shelf { bookshelf::TREE_HEIGHT } else { pitch };
            let (at, size) = selection_motion::inset(rows * pitch, row * shown, INSET);
            Some((path, Some(selection_motion::Target::new(at, size, pitch))))
        });
        self.indicator.follow_from(self.selected, target, move || {
            let top = self.offset.get() - self.top.get();
            Some((top, top + self.height.get()))
        });
        self.indicator
            .vertical(selection_motion::edge_bar().test_id("texzi.tree.selection"))
    }
}

/// How many rows lie above row `index`, and how much of it shows, while the
/// folders in `folds` are open by the given share.
fn place(depths: &[usize], folds: &[(usize, f32)], index: usize) -> (f32, f32) {
    let end = |i: usize| {
        depths[i + 1..]
            .iter()
            .position(|&depth| depth <= depths[i])
            .map_or(depths.len(), |n| i + 1 + n)
    };
    fn height(
        range: std::ops::Range<usize>,
        folds: &[(usize, f32)],
        end: &impl Fn(usize) -> usize,
    ) -> f32 {
        let Some(&(fold, open)) = folds.iter().find(|(i, _)| range.contains(i)) else {
            return range.len() as f32;
        };
        let last = end(fold);
        (fold + 1 - range.start) as f32
            + open * height(fold + 1..last, folds, end)
            + height(last..range.end, folds, end)
    }
    let mut above = 0.0;
    let mut bottom = f32::INFINITY;
    let mut from = 0;
    for &(fold, open) in folds.iter().filter(|(i, _)| *i < index) {
        let last = end(fold);
        if fold < from || index >= last {
            continue;
        }
        // Inside this folder: its rows stay in place, cut off at the bottom.
        above += height(from..fold + 1, folds, &|i| {
            if i == fold { fold + 1 } else { end(i) }
        });
        bottom = bottom.min(above + open * height(fold + 1..last, folds, &end));
        from = fold + 1;
    }
    above += height(from..index, folds, &end);
    (above, (bottom - above).clamp(0.0, 1.0))
}

// Every descendant row occupies exactly 28 DIP. Nest the reveal boxes so
// rapidly toggling a child during its parent's transition composes both.
fn rows(
    shell: &Shell,
    entries: &[TreeEntry],
    shelf: bool,
    render: &impl Fn(TreeEntry) -> AnyElement,
) -> Vec<AnyElement> {
    let mut content = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        let entry = &entries[i];
        let row = render(entry.clone());
        content.push(if shelf {
            view().mb(px(bookshelf::TREE_GAP)).child(row).into_element()
        } else {
            row
        });
        i += 1;
        let first = i;
        while i < entries.len() && entries[i].depth > entry.depth {
            i += 1;
        }
        if first == i {
            continue;
        }
        let children = rows(shell, &entries[first..i], shelf, render);
        if shell
            .folder_transitions
            .with_untracked(|items| items.iter().any(|m| m.path == entry.path))
        {
            let value = progress(shell, &entry.path);
            let height = signal(pitch(shelf) * (i - first) as f32);
            content.push(
                view()
                    .test_id("texzi.tree.reveal")
                    .overflow_hidden()
                    .flex_shrink_0()
                    .h(move || px(height.get() * value()))
                    .child(
                        view()
                            .flex_shrink_0()
                            .on_layout(move |b: &Bounds<Points>| {
                                if height.get_untracked() != b.size.height.0 {
                                    height.set(b.size.height.0);
                                }
                            })
                            .children(children),
                    )
                    .into_element(),
            );
        } else {
            content.extend(children);
        }
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selected_row_is_placed_by_its_number_through_nested_folds() {
        // a/ (b/ (c d) e) f
        let depths = [0, 1, 2, 2, 1, 0];
        for index in 0..6 {
            assert_eq!(place(&depths, &[], index), (index as f32, 1.0));
        }
        // `b` is half open: one row less above everything after it.
        let half = [(1, 0.5)];
        assert_eq!(place(&depths, &half, 1), (1.0, 1.0));
        assert_eq!(place(&depths, &half, 2), (2.0, 1.0));
        assert_eq!(place(&depths, &half, 3), (3.0, 0.0));
        assert_eq!(place(&depths, &half, 4), (3.0, 1.0));
        assert_eq!(place(&depths, &half, 5), (4.0, 1.0));
        // Both are moving: `a` shows half of 1 + 0.5 * 2 + 1 rows.
        let both = [(0, 0.5), (1, 0.5)];
        assert_eq!(place(&depths, &both, 2), (2.0, 0.5));
        assert_eq!(place(&depths, &both, 4), (3.0, 0.0));
        assert_eq!(place(&depths, &both, 5), (2.5, 1.0));
        assert_eq!(place(&depths, &[(0, 0.0)], 3), (3.0, 0.0));
        assert_eq!(place(&depths, &[(0, 0.0)], 5), (1.0, 1.0));
    }

    #[test]
    fn reveal_reverses_from_its_current_height_and_settles_on_time() {
        let at = sample(0., true, 65.);
        assert!(at > 0. && at < 1.);
        assert_eq!(sample(at, false, 0.), at);
        assert!(sample(at, false, 130.) < at);
        assert_eq!(sample(at, false, 190.), 0.);
        assert_eq!(sample(at, true, 220.), 1.);
    }
}
