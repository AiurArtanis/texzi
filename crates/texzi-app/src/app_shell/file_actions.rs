//! Commands are scoped to the concrete tab or folder for the whole operation.
use super::*;
use crate::i18n::text as tr;
use tab_actions::Target;
mod disk;
use disk::Entry;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    NewFile,
    NewFolder,
    Copy,
    Cut,
    Paste,
    Full,
    Relative,
    Rename,
    Reveal,
    Trash,
}
use Action::*;
#[derive(Clone, PartialEq, Eq)]
struct Hit {
    root: Option<PathBuf>,
    tab: Option<Target>,
    path: Option<PathBuf>,
}
impl Hit {
    fn folder(root: PathBuf, path: PathBuf) -> Self {
        Self {
            root: Some(root),
            tab: None,
            path: Some(path),
        }
    }
    fn tab(shell: &Shell, t: Target) -> Self {
        let doc = match t {
            Target::Document(id) => shell
                .docs
                .with(|docs| docs.iter().find(|d| d.id == id).cloned()),
            Target::Secondary(id) => shell.split.get().filter(|d| d.id == id),
            Target::Settings => None,
        };
        Self {
            root: shell.root.get(),
            tab: Some(t),
            path: doc.and_then(|d| d.path.get()),
        }
    }
    fn current(&self, s: &Shell) -> bool {
        if let Some(t) = self.tab {
            return tab_actions::exists(s, t) && Self::tab(s, t) == *self;
        }
        s.root.get() == self.root
            && self
                .path
                .as_ref()
                .zip(self.root.as_ref())
                .is_some_and(|(p, r)| p.starts_with(r))
    }
    fn is_root(&self) -> bool {
        self.tab.is_none() && self.path == self.root
    }
    fn relative(&self) -> Option<PathBuf> {
        let path = self.path.as_ref()?.strip_prefix(self.root.as_ref()?).ok()?;
        Some(if path.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            path.to_owned()
        })
    }
    fn capture(&self) -> Result<Entry, String> {
        let e = Entry::capture(
            self.path.as_deref().ok_or_else(changed)?,
            self.tab.is_none(),
        )
        .map_err(error)?;
        if self.tab.is_none()
            && !e.path.starts_with(
                self.root
                    .as_ref()
                    .ok_or_else(changed)?
                    .canonicalize()
                    .map_err(error)?,
            )
        {
            return Err(changed());
        }
        Ok(e)
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Request {
    hit: Hit,
    action: Action,
    entry: Entry,
}
pub(super) struct State {
    naming: Signal<Option<Request>>,
    clipboard: Signal<Option<(Entry, bool)>>,
}
impl State {
    pub(super) fn new() -> Self {
        Self {
            naming: signal(None),
            clipboard: signal(None),
        }
    }
}
fn error(e: std::io::Error) -> String {
    e.to_string()
}
fn changed() -> String {
    tr("files.changed").into()
}
fn busy(s: &Shell) -> bool {
    tab_actions::interactions_blocked(s)
        || s.saving_explicitly.get()
        || s.auto_saving.get().is_some()
        || s.folder_replace.in_progress()
}
fn label(a: Action, folder: bool) -> &'static str {
    tr(match a {
        NewFile => "files.newFile",
        NewFolder => "files.newFolder",
        Copy if folder => "files.copyFolder",
        Copy => "files.copyFile",
        Cut if folder => "files.cutFolder",
        Cut => "files.cutFile",
        Paste => "files.paste",
        Full => "files.full",
        Relative => "files.relative",
        Rename => "files.rename",
        Reveal if folder => "files.open",
        Reveal => "files.reveal",
        Trash => "files.trash",
    })
}
fn allowed(s: &Shell, h: &Hit, a: Action) -> bool {
    if h.path.is_none() || !h.current(s) || busy(s) {
        return false;
    }
    match a {
        Cut | Rename | Trash => !h.is_root(),
        Relative => h.relative().is_some(),
        NewFile | NewFolder => h.tab.is_none(),
        Paste => {
            h.tab.is_none()
                && s.files.clipboard.with(|clip| {
                    clip.as_ref()
                        .is_some_and(|(e, _)| !h.path.as_ref().unwrap().starts_with(&e.path))
                })
        }
        _ => true,
    }
}
fn item(s: &Rc<Shell>, h: &Hit, a: Action) -> impl IntoElement + use<> {
    let shell = s.clone();
    let hit = h.clone();
    let name = label(a, h.tab.is_none());
    let enabled = allowed(s, h, a);
    let key = match a {
        Rename => "F2",
        Trash => "Del",
        _ => "",
    };
    nsh_base::menu_item()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(name)
        .disabled(!enabled)
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_1()
                .opacity(if enabled { 1.0 } else { 0.45 })
                .child(text(name).text_size(px(12.0)))
                .child(
                    text(key)
                        .text_size(px(11.0))
                        .text_color(secondary_foreground),
                ),
        )
        .on_select(move |_: &()| start(&shell, &hit, a))
}
fn separator() -> impl IntoElement {
    nsh_base::menu_separator()
        .h(px(1.0))
        .my(px(4.0))
        .bg(divider)
}
fn operations(s: &Rc<Shell>, h: &Hit) -> View {
    let folder = h.tab.is_none();
    let enabled = allowed(s, h, Full);
    view()
        .child(item(s, h, Copy))
        .child(item(s, h, Cut))
        .child(folder.then(|| item(s, h, Paste)))
        .child(
            nsh_base::submenu()
                .disabled(!enabled)
                .offset(px(4.0))
                .popup_class("w-[202px] rounded-xl")
                .trigger(
                    view()
                        .h(px(28.0))
                        .px(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .rounded(px(6.0))
                        .label(tr("files.path"))
                        .app_class(CONTROL_STATES)
                        .opacity(if enabled { 1.0 } else { 0.45 })
                        .child(text(tr("files.path")).text_size(px(12.0)))
                        .child(shell_glyph("chevron-right", 10.0)),
                )
                .child(item(s, h, Full))
                .child(item(s, h, Relative)),
        )
        .child(folder.then(separator))
        .child(item(s, h, Rename))
        .child(item(s, h, Reveal))
        .child(item(s, h, Trash))
}
fn bind_actions(s: &Rc<Shell>, h: &Hit, opened: Signal<bool>) {
    if !opened.get() {
        return;
    }
    for (key, action) in [("f2", Rename), ("delete", Trash)] {
        if allowed(s, h, action) {
            let shell = s.clone();
            let hit = h.clone();
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if opened.get_untracked() {
                        opened.set(false);
                        start(&shell, &hit, action);
                    }
                },
            );
        }
    }
}
pub(super) fn tab(s: Rc<Shell>, target: Target, opened: Signal<bool>) -> View {
    let hit = Hit::tab(&s, target);
    bind_actions(&s, &hit, opened);
    operations(&s, &hit).child(separator())
}
pub(super) fn root_row(s: Rc<Shell>, root: PathBuf, shelf: bool) -> View {
    let name = display_path(&root);
    let row = view()
        .h(px(if shelf { bookshelf::TREE_HEIGHT } else { 28.0 }))
        .when(shelf, |view| view.mb(px(bookshelf::TREE_GAP)))
        .px(px(6.0))
        .justify_center()
        .role(AccessibilityRole::Button)
        .label(name.clone())
        .focusable(true)
        .app_class(CONTROL_STATES)
        .child(
            text(name)
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(12.0)),
        );
    directory(s, root.clone(), root, row)
}
pub(super) fn directory(s: Rc<Shell>, root: PathBuf, path: PathBuf, row: View) -> View {
    let hit = Hit::folder(root, path);
    let opened = signal(false);
    let menu_hit = hit.clone();
    let menu = s.clone();
    view()
        .child(
            nsh_base::context_menu()
                .open(move || Some(opened.get()))
                .on_open_change(move |event: &nsh_base::ContextMenuEvents| {
                    if let nsh_base::ContextMenuEvents::OpenChange(next, _) = event {
                        opened.set(*next)
                    }
                })
                .margin(px(5.0))
                .popup_class("w-[242px] rounded-xl")
                .popup_decoration(|_| local_glass_surface(px(12.0)))
                .trigger(row)
                .child(dynamic(move || {
                    bind_actions(&menu, &menu_hit, opened);
                    view()
                        .p(px(5.0))
                        .child(item(&menu, &menu_hit, NewFile))
                        .child(item(&menu, &menu_hit, NewFolder))
                        .child(separator())
                        .child(operations(&menu, &menu_hit))
                })),
        )
        .child(dynamic(move || {
            let request = s.files.naming.get()?;
            (request.hit == hit).then(|| field(s.clone(), request))
        }))
}
pub(super) fn new_file(s: &Rc<Shell>, root: &Path, path: &Path) {
    start(s, &Hit::folder(root.into(), path.into()), NewFile)
}
pub(super) fn cancel(s: &Shell) -> bool {
    if s.files.naming.get().is_none() {
        return false;
    }
    s.files.naming.set(None);
    true
}
pub(super) fn rename_overlay(s: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        let request = s.files.naming.get()?;
        request.hit.tab?;
        Some(
            nsh_core::element::overlay()
                .absolute()
                .top(px(44.0))
                .left(px(12.0))
                .w(px((s.content_width() - 24.0).clamp(0.0, 320.0)))
                .z_index(3)
                .window_drag(false)
                .child(field(s.clone(), request)),
        )
    })
}
fn field(s: Rc<Shell>, r: Request) -> View {
    let initial = if r.action == Rename {
        r.entry
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    };
    let value = signal(initial);
    let esc = s.clone();
    let old = r.clone();
    let submit = s.clone();
    let req = r.clone();
    let name = label(r.action, r.entry.folder);
    let input = nsh_core::element::input()
        .test_id("texzi.files.name")
        .auto_focus(true)
        .label(name)
        .placeholder(name)
        .h(px(28.0))
        .px(px(4.0))
        .min_w(px(0.0))
        .flex_1()
        .rounded(px(5.0))
        .focus(input_focus)
        .submit_behavior(nsh_core::SubmitBehavior::Submit)
        .value(move || value.get())
        .on_change(move |v: &str| value.set(v.into()))
        .on_key_press(move |key: &str| {
            if key == "Escape" && esc.files.naming.get().as_ref() == Some(&old) {
                cancel(&esc);
                esc.restore_editor_focus()
            }
        })
        .on_submit(move |v: &str| {
            if submit.files.naming.get().as_ref() != Some(&req) {
                return;
            }
            if !disk::valid(v) {
                submit.notice.set(tr("library.enterAValidFileName").into());
                return;
            }
            run(&submit, req.clone(), v.into());
        });
    view()
        .bg(|| color("paper"))
        .p(px(4.0))
        .child(view().flex_row().child(input).child(
            icon_button(CLOSE_ICON, tr("common.cancel"), 24.0, 12.0).on_press(move |_: &()| {
                cancel(&s);
                s.restore_editor_focus()
            }),
        ))
        .child(text(tr("files.enter")).text_size(px(11.0)))
}
/// Keep the target captured by the result, even if the active tab changes.
pub(super) fn spotlight_file(
    s: &Rc<Shell>,
    path: PathBuf,
    tab: Option<Target>,
    root: Option<PathBuf>,
    key: &str,
) {
    let hit = Hit {
        path: Some(path),
        tab,
        root,
    };
    let action = match key {
        "full" => Full,
        "relative" => Relative,
        "reveal" => Reveal,
        "trash" => Trash,
        "rename" => Rename,
        _ => return,
    };
    if allowed(s, &hit, action) {
        start(s, &hit, action);
    } else {
        report(s, action, tr("files.error"), &changed());
    }
}

fn report(s: &Rc<Shell>, action: Action, title: &str, message: &str) {
    if matches!(action, Reveal | Full | Relative) {
        s.notifications.file_error(title, message);
    } else {
        s.explain(title, message);
    }
}

fn explorer_path(s: &Shell, hit: &Hit, entry: &Entry) -> Result<PathBuf, String> {
    // The disk entry is captured on command dispatch. If the original was
    // moved and its name reused, that entry alone would authorize the wrong
    // file. Check the tab's own live handle before asking Explorer.
    if let Some(Target::Document(id) | Target::Secondary(id)) = hit.tab {
        let locations = s.tracked_file_locations.borrow();
        let location = locations.get(&id).ok_or_else(changed)?;
        if !save_status::same_path(&location.path, &entry.path)
            || !location.pinned.still_identifies(&entry.path)
        {
            return Err(changed());
        }
    }
    // The shell parses DOS/UNC names. Verify that stripping the verbatim
    // prefix did not normalize a special name to a different file.
    let shell_path = PathBuf::from(display_path(&entry.path));
    if entry.path.to_str().is_none() || !entry.matches(&shell_path) {
        return Err(changed());
    }
    Ok(shell_path)
}

fn start(s: &Rc<Shell>, h: &Hit, action: Action) {
    if !allowed(s, h, action) {
        return;
    }
    let entry = match h.capture() {
        Ok(e) => e,
        Err(e) => {
            report(s, action, tr("files.error"), &e);
            return;
        }
    };
    let request = Request {
        hit: h.clone(),
        action,
        entry,
    };
    match action {
        NewFile | NewFolder | Rename => s.files.naming.set(Some(request)),
        Copy | Cut => {
            s.files
                .clipboard
                .set(Some((request.entry.unpinned(), action == Cut)));
            s.notice.set(
                tr(if action == Cut {
                    "files.cut"
                } else {
                    "files.copied"
                })
                .into(),
            );
        }
        _ => run(s, request, String::new()),
    }
}

fn run(s: &Rc<Shell>, r: Request, name: String) {
    let action = r.action;
    if !allowed(s, &r.hit, r.action) || !r.entry.matches(&r.entry.path) {
        report(s, action, tr("files.error"), &changed());
        return;
    }
    cancel(s);
    s.saving_explicitly.set(true);
    let shell = s.clone();
    s.owner.run(move || {
        spawn(async move {
            let mut title = "files.error";
            let result = execute(&shell, r, name, &mut title).await;
            shell.saving_explicitly.set(false);
            if let Err(e) = result {
                report(&shell, action, tr(title), &e)
            } else {
                shell.restore_editor_focus()
            }
        });
    });
}
fn within(path: &Path, entry: &Entry) -> Option<PathBuf> {
    let old = PathBuf::from(display_path(&entry.path));
    let path = PathBuf::from(display_path(path));
    if let Ok(suffix) = path.strip_prefix(&old) {
        return Some(suffix.to_owned());
    }
    // Do not assume that distinct casings identify one file. The user can
    // enable case-sensitive Windows directories. Compare the live ancestor.
    let ancestor = path
        .ancestors()
        .find(|p| p.components().count() == old.components().count())?;
    if !ancestor.as_os_str().eq_ignore_ascii_case(old.as_os_str()) || !entry.matches(ancestor) {
        return None;
    }
    path.strip_prefix(ancestor).ok().map(Path::to_owned)
}
fn affected(s: &Shell, entry: &Entry) -> Vec<(Rc<Document>, PathBuf)> {
    let mut docs = s.docs.get();
    if let Some(d) = s.split.get() {
        docs.push(d)
    }
    docs.into_iter()
        .filter_map(|d| {
            let suffix = within(&d.path.get()?, entry)?;
            Some((d, suffix))
        })
        .collect()
}
// Recheck on the UI thread just before dispatch. A name reused by a
// replacement must not inherit the original document's permission to move.
fn can_mutate(s: &Shell, entry: &Entry) -> bool {
    if s.folder_replace.reserves_inside(&entry.path) {
        return false;
    }
    let tracked = s.tracked_file_locations.borrow();
    affected(s, entry).iter().all(|(doc, _)| {
        !doc.gate.busy()
            && doc.path.get().is_some_and(|p| {
                tracked.get(&doc.id).is_some_and(|location| {
                    save_status::same_path(&location.path, &p)
                        && location.pinned.still_identifies(&p)
                })
            })
    })
}
type Views = Vec<(Rc<Document>, PathBuf)>;
fn unchanged_views(current: &Views, approved: &Views) -> bool {
    current.len() == approved.len()
        && current.iter().all(|(d, suffix)| {
            approved
                .iter()
                .any(|(before, old)| Rc::ptr_eq(d, before) && suffix == old)
        })
}
fn recycle_blocked(s: &Shell, doc: &Document) -> bool {
    doc.needs_close_confirmation()
        || doc.gate.busy()
        || s.tab_actions.locked(Target::Document(doc.id))
}
// NTFS rejects a directory rename while *any descendant* is open, even
// with FILE_SHARE_DELETE. Release only this window's redundant observers,
// retaining the directory witness and an identity for each child. Editors,
// their stores and the ordinary save baselines do not participate.
struct FolderPins(Vec<(u64, PathBuf, PathBuf, file_location::FileIdentity)>);
impl FolderPins {
    fn release(s: &Shell, entry: &Entry) -> Result<Self, String> {
        if !entry.folder {
            return Ok(Self(vec![]));
        }
        let mut locations = s.tracked_file_locations.borrow_mut();
        let mut pins = vec![];
        for (&id, location) in locations.iter() {
            let Some(suffix) = within(&location.path, entry) else {
                continue;
            };
            if !location.pinned.still_identifies(&location.path)
                || Arc::strong_count(&location.pinned) != 1
            {
                return Err(changed());
            }
            pins.push((
                id,
                location.path.clone(),
                suffix,
                location.pinned.identity(),
            ));
        }
        let mut checks = s.disk_checks.borrow_mut();
        for (id, _, _, _) in &pins {
            checks.remove(id);
            locations.remove(id);
        }
        Ok(Self(pins))
    }
    fn restore(self, s: &Shell, moved: Option<&Path>) -> bool {
        let mut complete = true;
        for (id, old, suffix, identity) in self.0 {
            let path = moved.map_or(old, |base| base.join(suffix));
            let Ok(pin) = file_location::FileLocation::pin(&path) else {
                complete = false;
                continue;
            };
            if pin.identity() != identity || s.tracked_file_locations.borrow().contains_key(&id) {
                complete = false;
                continue;
            }
            s.tracked_file_locations.borrow_mut().insert(
                id,
                TrackedFileLocation {
                    path: path.clone(),
                    pinned: Arc::new(pin),
                },
            );
        }
        complete
    }
}

fn update_paths(s: &Rc<Shell>, old: &Entry, target: &Path, before: Views) {
    super::bookmarks::moved(s, &old.path, target);
    // Closed tabs hold no handle, so nothing else reports this move to them.
    for entry in s.closed.borrow().iter() {
        if let ClosedTab::Document(doc) = entry
            && let Some(location) = s.closed_file_locations.borrow_mut().get_mut(&doc.id)
            && doc.path.get().as_ref() == Some(&location.path)
            && let Some(suffix) = within(&location.path, old)
        {
            location.path = if suffix.as_os_str().is_empty() {
                target.to_owned()
            } else {
                target.join(suffix)
            };
            doc.path.set(Some(location.path.clone()));
        }
    }
    // A newly opened tab has its own binding, even if it is a hard link
    // to the moved document. Only the original view set follows this move.
    s.recent
        .update(|paths| paths.retain(|path| within(path, old).is_none()));
    for (doc, suffix) in before {
        let path = if suffix.as_os_str().is_empty() {
            target.to_owned()
        } else {
            target.join(suffix)
        };
        // A file opened under a reused source name while the worker was
        // running must never be rebound to someone else's moved bytes.
        if !s.contains_view(&doc)
            || !s
                .tracked_file_locations
                .borrow()
                .get(&doc.id)
                .is_some_and(|location| location.pinned.still_identifies(&path))
        {
            continue;
        }
        if let Some(large) = &doc.large {
            large.moved_to(path.clone());
        }
        s.bind_saved_path(&doc, &path);
        s.pin_file_location(doc.id, &path);
        s.remember(&path);
    }
    s.expanded.update(|paths| {
        for path in paths {
            if let Some(suffix) = within(path, old) {
                *path = if suffix.as_os_str().is_empty() {
                    target.to_owned()
                } else {
                    target.join(suffix)
                }
            }
        }
    });
    session_recovery::checkpoint(s, true);
}
fn paste_problem(kind: std::io::ErrorKind, dest: &Path) -> Option<(&'static str, String)> {
    let (title, key) = match kind {
        std::io::ErrorKind::AlreadyExists => {
            ("files.pasteConflictTitle", "files.pasteConflictBody")
        }
        std::io::ErrorKind::PermissionDenied => ("files.pasteDeniedTitle", "files.pasteDeniedBody"),
        _ => return None,
    };
    Some((
        title,
        crate::i18n::format(
            key,
            &[
                ("dest", &display_path(dest.parent()?)),
                ("name", &dest.file_name()?.to_string_lossy()),
            ],
        ),
    ))
}
async fn execute(
    s: &Rc<Shell>,
    r: Request,
    name: String,
    title: &mut &'static str,
) -> Result<(), String> {
    let Request { entry, hit, action } = r;
    match action {
        NewFile => {
            let root = hit.root.ok_or_else(changed)?;
            if !entry.matches(&entry.path) {
                return Err(changed());
            }
            bookshelf_new_file::inline(s, root, entry.path, name).await?;
        }
        NewFolder => {
            entry.create_directory(&name).map_err(error)?;
            s.expanded.update(|paths| {
                if !paths.contains(&entry.path) {
                    paths.push(entry.path)
                }
            });
        }
        Full | Relative => {
            let path = if action == Full {
                entry.path
            } else {
                hit.relative().ok_or_else(changed)?
            };
            if !matches!(
                nsh_core::element::set_clipboard(display_path(&path)).await,
                nsh_core::element::ClipboardWrite::Written
            ) {
                return Err(tr("large.clipboardDidNotConfirmTheCopy").into());
            }
        }
        Reveal => {
            if entry.folder {
                nsh_core::element::open_path(entry.path).await?
            } else {
                nsh_core::element::reveal_path(explorer_path(s, &hit, &entry)?).await?
            }
        }
        Rename | Paste => {
            let (src, parent, name, moving) = if action == Rename {
                let parent = Entry::capture(entry.path.parent().ok_or_else(changed)?, true)
                    .map_err(error)?;
                (entry, parent, name, true)
            } else {
                let (src, moving) = s.files.clipboard.get().ok_or_else(changed)?;
                let name = src
                    .path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .ok_or_else(changed)?
                    .to_owned();
                (src, entry, name, moving)
            };
            let dest = parent.path.join(&name);
            // A tab closed a moment ago may still hold a file in here. The
            // claim lasts until the closed tabs know the new path as well.
            let _claim = if moving && src.folder {
                let claim = s.await_release(&src.path).await?;
                let check = src.clone();
                if !blocking(move || check.matches(&check.path))
                    .await
                    .map_err(|e| e.to_string())?
                {
                    return Err(changed());
                }
                Some(claim)
            } else {
                None
            };
            if s.folder_replace.reserves_inside(&dest)
                || (moving && !can_mutate(s, &src))
                || save_status::opened_document(s, &dest).is_some()
                || moving
                    && (s
                        .root
                        .get()
                        .is_some_and(|root| within(&root, &src).is_some())
                        || affected(s, &src).iter().any(|(d, _)| d.gate.busy()))
            {
                return Err(changed());
            }
            let original = src.clone();
            let before = affected(s, &src);
            let pins = if moving {
                FolderPins::release(s, &src)?
            } else {
                FolderPins(vec![])
            };
            s.modal.set(true);
            let result = blocking(move || src.transfer(&parent, &name, moving)).await;
            s.modal.set(false);
            let restored = pins.restore(
                s,
                result
                    .as_ref()
                    .ok()
                    .and_then(|r| r.as_ref().ok())
                    .map(PathBuf::as_path),
            );
            let target = result.map_err(|e| e.to_string())?.map_err(|e| {
                if action == Paste
                    && original.folder
                    && let Some((key, mut message)) = paste_problem(e.kind(), &dest)
                {
                    *title = key;
                    if !moving && e.kind() != std::io::ErrorKind::AlreadyExists && dest.exists() {
                        s.expanded.update(|_| {});
                        message = crate::i18n::format(
                            "files.partial",
                            &[("path", &display_path(&dest)), ("error", &message)],
                        );
                    }
                    return message;
                }
                if moving || e.kind() == std::io::ErrorKind::AlreadyExists {
                    return e.to_string();
                }
                s.expanded.update(|_| {});
                crate::i18n::format(
                    "files.partial",
                    &[("path", &display_path(&dest)), ("error", &e)],
                )
            })?;
            if moving {
                update_paths(s, &original, &target, before);
                if action == Paste {
                    s.files.clipboard.set(None);
                }
            }
            s.expanded.update(|_| {});
            if !restored {
                return Err(changed());
            }
        }
        Trash => {
            let protected = |doc: &Document| recycle_blocked(s, doc);
            if affected(s, &entry).iter().any(|(d, _)| protected(d)) {
                return Err(tr("files.busy").into());
            }
            if !can_mutate(s, &entry) {
                return Err(changed());
            }
            let approved = affected(s, &entry);
            let answer = s
                .save_dialog(|| {
                    nsh_base::alert_dialog()
                        .title(tr("files.trash"))
                        .description(display_path(&entry.path))
                        .cancel("cancel", tr("common.cancel"))
                        .destructive("recycle", tr("files.trash"))
                        .close_on_escape(true)
                        .close_on_backdrop_press(true)
                        .show()
                })
                .await?;
            if answer.action.as_deref() != Some("recycle") {
                return Ok(());
            }
            if !hit.current(s)
                || hit.is_root()
                || affected(s, &entry).iter().any(|(d, _)| protected(d))
            {
                return Err(changed());
            }
            let _claim = if entry.folder {
                Some(s.await_release(&entry.path).await?)
            } else {
                None
            };
            let check = entry.clone();
            blocking(move || check.check_tree())
                .await
                .map_err(|e| e.to_string())?
                .map_err(error)?;
            if !hit.current(s)
                || !can_mutate(s, &entry)
                || affected(s, &entry).iter().any(|(d, _)| protected(d))
            {
                return Err(changed());
            }
            let live = affected(s, &entry);
            if !unchanged_views(&live, &approved) {
                return Err(changed());
            }
            let pin = entry.clone();
            let path = PathBuf::from(display_path(&entry.path));
            let pins = FolderPins::release(s, &entry)?;
            s.modal.set(true);
            let recycled =
                nsh_platform_windows::recycle_workspace_folder(path, move |p| pin.matches(p)).await;
            s.modal.set(false);
            if let Err(message) = recycled {
                pins.restore(s, None);
                return Err(message);
            }
            s.recent
                .update(|paths| paths.retain(|p| within(p, &entry).is_none()));
            let docs = affected(s, &entry);
            if docs.iter().any(|(d, _)| protected(d)) || !unchanged_views(&docs, &approved) {
                // Shell already completed. Preserve every buffer if membership changed.
                s.expanded.update(|_| {});
                return Err(tr("files.membershipChanged").into());
            }
            for (doc, _) in &docs {
                if !docs
                    .iter()
                    .any(|(other, _)| other.id == doc.id && protected(other))
                    && s.docs.with(|ds| ds.iter().any(|d| d.id == doc.id))
                {
                    s.remove_tab(doc.id, CloseHistory::Forget);
                }
            }
            s.expanded
                .update(|paths| paths.retain(|p| within(p, &entry).is_none()));
            session_recovery::checkpoint(s, true);
        }
        Copy | Cut => return Err(changed()),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
