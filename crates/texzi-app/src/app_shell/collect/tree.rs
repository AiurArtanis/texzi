//! Selection belongs to this workspace only. A context command on an unselected
//! row never collects a previously chosen (possibly collapsed) group.
use super::*;
use nsh_core::prelude::view as container;

type Selection = Option<(PathBuf, Vec<PathBuf>)>;

pub(in crate::app_shell) fn marked(s: &Shell, path: &Path) -> Option<bool> {
    s.collect.picks.with(|state| {
        state
            .as_ref()
            .filter(|(r, _)| s.root.with(|current| current.as_ref() == Some(r)))
            .map(|(_, items)| items.iter().any(|p| p == path))
    })
}

pub(in crate::app_shell) fn toggle(s: &Shell, root: &Path, path: &Path) -> bool {
    if s.root.with_untracked(|r| r.as_deref() != Some(root)) || !path.starts_with(root) {
        return true;
    }
    if !s
        .collect
        .picks
        .with_untracked(|p| p.as_ref().is_some_and(|(r, _)| r == root))
    {
        return false;
    }
    s.collect.picks.update(|selection| {
        if let Some((_, items)) = selection {
            if let Some(i) = items.iter().position(|p| p == path) {
                items.remove(i);
            } else {
                items.push(path.to_owned());
            }
        }
    });
    true
}

fn scope(selection: &Selection, root: &Path, path: Option<&Path>) -> Vec<PathBuf> {
    if let Some((r, picks)) = selection
        && r == root
        && path.is_none_or(|p| picks.iter().any(|i| i == p))
    {
        picks.clone()
    } else {
        path.into_iter().map(Path::to_owned).collect()
    }
}
pub(super) fn picked(s: &Shell) -> Vec<PathBuf> {
    s.root.with_untracked(|r| {
        r.as_deref()
            .map(|root| s.collect.picks.with_untracked(|p| scope(p, root, None)))
            .unwrap_or_default()
    })
}

pub(in crate::app_shell) fn tools(s: Rc<Shell>, root: PathBuf) -> impl IntoElement {
    dynamic(move || {
        let active = s.collect.picks.with(|p| {
            p.as_ref()
                .filter(|(r, _)| r == &root)
                .map(|(_, items)| items.len())
        });
        let shell = s.clone();
        let base = root.clone();
        let label = tr(if active.is_some() {
            "collect.exit"
        } else {
            "collect.multi"
        });
        let mut line = container()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(
                center_action(nsh_base::button())
                    .h(px(28.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .app_class(CONTROL_STATES)
                    .accessibility_label(label)
                    .child(text(label).text_size(px(12.0)))
                    .on_press(move |_: &()| {
                        if shell.root.with_untracked(|p| p.as_ref() == Some(&base)) {
                            shell
                                .collect
                                .picks
                                .set(active.is_none().then(|| (base.clone(), vec![])));
                        }
                    }),
            );
        if let Some(n) = active {
            let shell = s.clone();
            let base = root.clone();
            line = line.child(
                center_action(nsh_base::button())
                    .h(px(28.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .app_class(CONTROL_STATES)
                    .disabled(n == 0)
                    .accessibility_label(tr("collect.title"))
                    .child(crate::origami_icons::glyph("blitz-collect", 15.0))
                    .child(text(format!("{} ({n})", tr("collect.title"))).text_size(px(12.0)))
                    .on_press(move |_: &()| {
                        if shell.root.with_untracked(|p| p.as_ref() == Some(&base))
                            && !shell.modal.get()
                        {
                            let rows = picked(&shell);
                            if !rows.is_empty() {
                                paths(&shell, rows);
                            }
                        }
                    }),
            );
        }
        line
    })
}

pub(in crate::app_shell) fn command(
    s: Rc<Shell>,
    root: PathBuf,
    path: PathBuf,
) -> impl IntoElement {
    let choices = s.collect.picks.with(|p| scope(p, &root, Some(&path)));
    let title = tr("collect.title");
    let caption = if choices.len() > 1 {
        format!("{title} ({})", choices.len())
    } else {
        title.to_owned()
    };
    nsh_base::menu_item()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(title)
        .child(
            container()
                .flex_row()
                .gap(px(6.0))
                .items_center()
                .child(crate::origami_icons::glyph("blitz-collect", 15.0))
                .child(text(caption).text_size(px(12.0))),
        )
        .on_select(move |_: &()| {
            if s.root.with_untracked(|p| p.as_ref() == Some(&root))
                && !s.modal.get()
                && !s.handoff_pending.get_untracked()
                && path.starts_with(&root)
                && s.collect
                    .picks
                    .with_untracked(|p| scope(p, &root, Some(&path)))
                    == choices
            {
                paths(&s, choices.clone());
            }
        })
}

pub(in crate::app_shell) fn file(
    s: Rc<Shell>,
    root: PathBuf,
    path: PathBuf,
    button: nsh_base::ButtonElement,
) -> impl IntoElement {
    nsh_base::context_menu()
        .margin(px(5.0))
        .popup_class("w-[242px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(container().child(button))
        .child(dynamic(move || {
            container()
                .p(px(5.0))
                .child(command(s.clone(), root.clone(), path.clone()))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_only_uses_the_selected_group_inside_its_workspace() {
        let root = Path::new("workspace");
        let picks = vec![root.join("b"), root.join("a")];
        let selection = Some((root.to_owned(), picks.clone()));
        assert_eq!(scope(&selection, root, None), picks);
        assert_eq!(scope(&selection, root, Some(&picks[1])), picks);
        assert_eq!(
            scope(&selection, root, Some(&root.join("c"))),
            vec![root.join("c")]
        );
        assert!(scope(&selection, Path::new("other"), None).is_empty());
    }
}
