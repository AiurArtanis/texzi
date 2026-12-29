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

// Every descendant row occupies exactly 28 DIP. Nest the reveal boxes so
// rapidly toggling a child during its parent's transition composes both.
pub(super) fn rows(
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
            let pitch = if shelf {
                bookshelf::TREE_HEIGHT + bookshelf::TREE_GAP
            } else {
                28.0
            };
            let height = signal(pitch * (i - first) as f32);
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
    fn reveal_reverses_from_its_current_height_and_settles_on_time() {
        let at = sample(0., true, 65.);
        assert!(at > 0. && at < 1.);
        assert_eq!(sample(at, false, 0.), at);
        assert!(sample(at, false, 130.) < at);
        assert_eq!(sample(at, false, 190.), 0.);
        assert_eq!(sample(at, true, 220.), 1.);
    }
}
