//! Commands are scoped to the concrete tab or folder for the whole operation.
//!
//! The UI thread never opens a file here, since a device can take any time to
//! reply. A worker answers questions about the disk, the UI thread then checks
//! that the tabs are still the ones it asked about, and acts on the answer.
use super::*;
use crate::i18n::text as tr;
use file_location::{FileIdentity, FileLocation, Refused, approach};
use reopen_tab::Wanted;
use std::{collections::HashSet, sync::Weak, time::Duration};
use tab_actions::Target;
mod disk;
use disk::Entry;

/// How long a command waits for the disk before it says so. This covers only
/// questions. A move or a copy that has begun always runs to its end.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// What a worker that answers a question knows about its caller. It asks before
/// each step, so that an answer nobody waits for any more opens nothing, and it
/// has its ticket cover each place before it opens something there.
struct Look {
    stop: Arc<AtomicBool>,
    // None for work that is waited for to its end.
    held: Option<file_release::Held>,
    // Folders with no link on the way. One question looks at each only once.
    plain: RefCell<HashSet<PathBuf>>,
    // A place was closed to it, so its answer is not about the disk.
    refused: Cell<bool>,
    #[cfg(test)]
    probe: Option<Probe>,
}
/// Lets a test act on the worker, right before it opens the path.
#[cfg(test)]
type Probe = Arc<dyn Fn(&Path) + Send + Sync>;

impl Look {
    fn new(stop: Arc<AtomicBool>, held: Option<file_release::Held>) -> Self {
        Self {
            stop,
            held,
            plain: RefCell::default(),
            refused: Cell::new(false),
            #[cfg(test)]
            probe: None,
        }
    }
    fn unlimited() -> Self {
        Self::new(Arc::default(), None)
    }
    fn go(&self) -> std::io::Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
    /// Call this before `path` is opened, and hold nothing from elsewhere then:
    /// the ticket covers one place at a time.
    fn enter(&self, path: &Path) -> std::io::Result<()> {
        self.go()?;
        let Some(held) = &self.held else {
            return Ok(());
        };
        let known = path
            .parent()
            .is_some_and(|folder| self.plain.borrow().contains(folder))
            && held.settle(path)
            && std::fs::symlink_metadata(path).is_ok_and(|entry| !entry.is_symlink());
        if !known {
            let go = || self.go().is_ok();
            let at = approach(path, held, &go).map_err(|refused| match refused {
                Refused::Occupied => {
                    self.refused.set(true);
                    std::io::ErrorKind::ResourceBusy.into()
                }
                Refused::Stopped => std::io::ErrorKind::TimedOut.into(),
                Refused::Unresolved(error) => error,
            })?;
            if at == path
                && let Some(folder) = path.parent()
            {
                self.plain.borrow_mut().insert(folder.to_owned());
            }
        }
        self.go()?;
        #[cfg(test)]
        if let Some(probe) = &self.probe {
            probe(path);
        }
        Ok(())
    }
}

/// Ask the disk about `path`. The ticket starts before the worker does and ends
/// after its last handle, however late that is. So a folder that a stuck answer
/// still uses is known to be in use. `claim` is the caller's own on that folder.
async fn ask<R: Send + 'static>(
    s: &Shell,
    path: &Path,
    claim: Option<&file_release::Moving>,
    question: impl FnOnce(&Look) -> R + Send + 'static,
) -> Result<R, String> {
    let late = || tr("shell.reopenTimedOut").to_owned();
    // Every try adds a thread, and a dead device gives none of them back.
    if s.releases.stuck(path, ANSWER_LIMIT) {
        return Err(late());
    }
    let held = match claim {
        Some(claim) => claim.check(path),
        None => s.releases.check(path),
    };
    let wanted = Wanted(Arc::default());
    let look = Look::new(wanted.0.clone(), Some(held.ok_or_else(late)?));
    #[cfg(test)]
    let look = Look {
        probe: s.files.probe.borrow().clone(),
        ..look
    };
    let answer = file_release::bounded(ANSWER_LIMIT, wanted.0.clone(), move || {
        let answer = question(&look);
        // Dropped in this order: what the answer holds open, then the ticket.
        (answer, look)
    });
    let (answer, look) = answer.await.ok_or_else(late)?;
    if look.refused.get() {
        return Err(late());
    }
    Ok(answer)
}

/// Work that changes the disk. It is waited for however long it takes.
async fn perform<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
) -> Result<R, String> {
    blocking(work).await.map_err(|error| error.to_string())
}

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
    fn capture(&self, look: &Look) -> Result<Entry, String> {
        // The root comes first, since the entry stays open.
        let root = if self.tab.is_none() {
            let root = self.root.as_deref().ok_or_else(changed)?;
            look.enter(root).map_err(error)?;
            Some(root.canonicalize().map_err(error)?)
        } else {
            None
        };
        let path = self.path.as_deref().ok_or_else(changed)?;
        let e = Entry::capture_in(look, path, self.tab.is_none()).map_err(error)?;
        if root.is_some_and(|root| !e.path.starts_with(root)) {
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
    // A command is still asking the disk what it was called on.
    capturing: Cell<bool>,
    // Goes up when the user turns to closing the window. A command that began
    // before has no claim on the user's attention after that.
    turn: Cell<u64>,
    #[cfg(test)]
    probe: RefCell<Option<Probe>>,
}
impl State {
    pub(super) fn new() -> Self {
        Self {
            naming: signal(None),
            clipboard: signal(None),
            capturing: Cell::new(false),
            turn: Cell::new(0),
            #[cfg(test)]
            probe: RefCell::default(),
        }
    }
    /// The commands that still ask the disk are not wanted any more.
    pub(super) fn expire(&self) {
        self.turn.set(self.turn.get() + 1);
    }
    #[cfg(test)]
    pub(in crate::app_shell) fn before_opening(
        &self,
        probe: impl Fn(&Path) + Send + Sync + 'static,
    ) {
        self.probe.replace(Some(Arc::new(probe)));
    }
    #[cfg(test)]
    pub(in crate::app_shell) fn asking(&self) -> bool {
        self.capturing.get()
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

/// A question is open or the window is closing. A command that ends now must
/// not open a dialog of its own: closing that one would also clear the mark of
/// the first, and let commands through while the tabs are being recorded.
fn engaged(s: &Shell) -> bool {
    s.modal.get() || s.leaving.get() || s.handoff_pending.get() || session_recovery::recording(s)
}

fn report(s: &Rc<Shell>, action: Action, title: &str, message: &str) {
    if matches!(action, Reveal | Full | Relative) || engaged(s) {
        s.notifications.file_error(title, message);
    } else {
        s.explain(title, message);
    }
}

/// The file that the tab of `hit` really has open, or None for a folder.
fn pinned_file(s: &Shell, hit: &Hit, entry: &Entry) -> Result<Option<FileIdentity>, String> {
    let Some(Target::Document(id) | Target::Secondary(id)) = hit.tab else {
        return Ok(None);
    };
    let locations = s.tracked_file_locations.borrow();
    let location = locations.get(&id).ok_or_else(changed)?;
    if !save_status::same_path(&location.path, &entry.path) || location.pinned.is_displaced() {
        return Err(changed());
    }
    Ok(Some(location.pinned.identity()))
}

/// The disk entry is captured on command dispatch. If the original was moved
/// and its name reused, that entry alone would authorize the wrong file. Check
/// the tab's own live file before asking Explorer. The answer may wait for the
/// disk, so ask it on a worker. It takes no handle along.
fn explorer_path(
    s: &Shell,
    hit: &Hit,
    entry: &Entry,
) -> Result<impl FnOnce(&Look) -> Result<PathBuf, String> + Send + use<>, String> {
    let pinned = pinned_file(s, hit, entry)?;
    let entry = entry.clone().unpinned();
    Ok(move |look: &Look| {
        if pinned.is_some_and(|pinned| !leads_to(look, &entry.path, pinned)) {
            return Err(changed());
        }
        // The shell parses DOS/UNC names. Verify that stripping the verbatim
        // prefix did not normalize a special name to a different file.
        let shell_path = PathBuf::from(display_path(&entry.path));
        if entry.path.to_str().is_none() || !entry.matches_in(look, &shell_path) {
            return Err(changed());
        }
        Ok(shell_path)
    })
}
fn leads_to(look: &Look, path: &Path, file: FileIdentity) -> bool {
    look.enter(path).is_ok() && FileIdentity::read(path).ok() == Some(file)
}
/// Whether the entry is still where it was.
async fn unmoved(
    s: &Shell,
    entry: &Entry,
    claim: Option<&file_release::Moving>,
) -> Result<bool, String> {
    let check = entry.clone().unpinned();
    ask(s, &entry.path, claim, move |look| {
        check.matches_in(look, &check.path)
    })
    .await
}

fn start(s: &Rc<Shell>, h: &Hit, action: Action) {
    if !allowed(s, h, action) || s.files.capturing.replace(true) {
        return;
    }
    let (shell, hit) = (s.clone(), h.clone());
    let turn = s.files.turn.get();
    s.owner.run(move || {
        spawn(async move {
            let (target, path) = (hit.clone(), hit.path.clone().unwrap_or_default());
            let entry = ask(&shell, &path, None, move |look| {
                let entry = target.capture(look)?;
                // A clipboard entry must not keep its folder open.
                Ok(if matches!(action, Copy | Cut) {
                    entry.unpinned()
                } else {
                    entry
                })
            })
            .await
            .and_then(|entry| entry);
            shell.files.capturing.set(false);
            // Tabs, the folder and running work may have changed meanwhile.
            let expired = shell.files.turn.get() != turn || engaged(&shell) || !hit.current(&shell);
            let message = match entry {
                Ok(entry) if !expired && allowed(&shell, &hit, action) => {
                    captured(&shell, Request { hit, action, entry });
                    return;
                }
                Ok(entry) => {
                    // It holds the entry open, and closing can take its time.
                    shell.releases.close(&path, move || drop(entry));
                    changed()
                }
                Err(error) => error,
            };
            if expired {
                expire_quietly(&shell, &message);
            } else {
                report(&shell, action, tr("files.error"), &message);
            }
        });
    });
}

/// Tell what came of a command that the user has moved on from.
fn expire_quietly(s: &Shell, message: &str) {
    if !s.leaving.get() {
        s.notifications.file_error(tr("files.error"), message);
    }
}

fn captured(s: &Rc<Shell>, request: Request) {
    let action = request.action;
    match action {
        NewFile | NewFolder | Rename => s.files.naming.set(Some(request)),
        Copy | Cut => {
            s.files.clipboard.set(Some((request.entry, action == Cut)));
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
    if !allowed(s, &r.hit, r.action) {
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
            } else if !engaged(&shell) {
                shell.restore_editor_focus()
            }
        });
    });
}
fn within(look: &Look, path: &Path, entry: &Entry) -> Option<PathBuf> {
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
    if !ancestor.as_os_str().eq_ignore_ascii_case(old.as_os_str())
        || !entry.matches_in(look, ancestor)
    {
        return None;
    }
    path.strip_prefix(ancestor).ok().map(Path::to_owned)
}
/// Which known paths are at or below an entry. Built on a worker, because two
/// spellings of a name can need the disk. Asking it afterwards does not.
#[derive(Default)]
struct Inside {
    old: PathBuf,
    // Paths that only a comparison on disk could place.
    respelled: HashMap<PathBuf, PathBuf>,
}
impl Inside {
    fn find(look: &Look, entry: &Entry, paths: &[PathBuf]) -> Self {
        let mut found = Self {
            old: PathBuf::from(display_path(&entry.path)),
            respelled: HashMap::new(),
        };
        for path in paths {
            if found.suffix(path).is_none()
                && let Some(suffix) = within(look, path, entry)
            {
                found.respelled.insert(path.clone(), suffix);
            }
        }
        found
    }
    fn suffix(&self, path: &Path) -> Option<PathBuf> {
        PathBuf::from(display_path(path))
            .strip_prefix(&self.old)
            .ok()
            .map(Path::to_owned)
            .or_else(|| self.respelled.get(path).cloned())
    }
}
/// `target` for the moved entry itself, or the same place below it.
fn beneath(target: &Path, suffix: &Path) -> PathBuf {
    if suffix.as_os_str().is_empty() {
        target.to_owned()
    } else {
        target.join(suffix)
    }
}

/// What the tabs show and hold, as the UI thread knows it.
struct Seen {
    views: Vec<(Rc<Document>, PathBuf)>,
    // Weak: a pin that is about to close must have no other owner.
    pins: Vec<(u64, PathBuf, Weak<FileLocation>)>,
}
impl Seen {
    fn now(s: &Shell) -> Self {
        let mut docs = s.docs.get();
        if let Some(d) = s.split.get() {
            docs.push(d)
        }
        Self {
            views: docs
                .into_iter()
                .filter_map(|d| d.path.get().map(|path| (d, path)))
                .collect(),
            pins: s
                .tracked_file_locations
                .borrow()
                .iter()
                .map(|(&id, at)| (id, at.path.clone(), Arc::downgrade(&at.pinned)))
                .collect(),
        }
    }
    fn still(&self, s: &Shell) -> bool {
        let now = Self::now(s);
        let same_view = |(doc, path): &(Rc<Document>, PathBuf)| {
            now.views
                .iter()
                .any(|(other, at)| Rc::ptr_eq(doc, other) && path == at)
        };
        let same_pin = |(id, path, pin): &(u64, PathBuf, Weak<FileLocation>)| {
            now.pins
                .iter()
                .any(|(other, at, held)| id == other && path == at && pin.ptr_eq(held))
        };
        now.views.len() == self.views.len()
            && now.pins.len() == self.pins.len()
            && self.views.iter().all(same_view)
            && self.pins.iter().all(same_pin)
    }
    fn question(&self, s: &Shell, entry: &Entry) -> Question {
        let mut paths: Vec<_> = self.views.iter().map(|(_, path)| path.clone()).collect();
        paths.extend(self.pins.iter().map(|(_, path, _)| path.clone()));
        let closed = s.closed_file_locations.borrow();
        paths.extend(closed.values().map(|location| location.path.clone()));
        paths.extend(s.root.get());
        paths.extend(s.recent.get());
        paths.extend(s.expanded.get());
        paths.extend(super::bookmarks::marked_paths(s));
        paths.sort();
        paths.dedup();
        Question {
            entry: entry.clone().unpinned(),
            paths,
            pins: self
                .pins
                .iter()
                .filter_map(|(id, path, pin)| Some((*id, path.clone(), pin.upgrade()?.identity())))
                .collect(),
        }
    }
}

/// Everything about `entry` that only the disk can answer. It owns no handle: a
/// worker that got stuck with a pin would keep the folder of that tab in use.
struct Question {
    entry: Entry,
    paths: Vec<PathBuf>,
    pins: Vec<(u64, PathBuf, FileIdentity)>,
}
impl Question {
    fn answer(self, look: &Look) -> Answer {
        let inside = Inside::find(look, &self.entry, &self.paths);
        let pins = self
            .pins
            .into_iter()
            .filter_map(|(id, path, identity)| {
                let suffix = inside.suffix(&path)?;
                Some(Pinned {
                    id,
                    suffix,
                    identity,
                    live: leads_to(look, &path, identity),
                    path,
                })
            })
            .collect();
        Answer { inside, pins }
    }
}
struct Answer {
    inside: Inside,
    pins: Vec<Pinned>,
}
/// The file of one tab below the entry.
#[derive(Clone)]
struct Pinned {
    id: u64,
    path: PathBuf,
    suffix: PathBuf,
    identity: FileIdentity,
    // The path still led to that file.
    live: bool,
}

/// An answer, given while the tabs were the ones it is about.
async fn survey(
    s: &Shell,
    entry: &Entry,
    claim: Option<&file_release::Moving>,
) -> Result<Answer, String> {
    // Another tab may open while the disk is asked. Then ask once more.
    for _ in 0..3 {
        let seen = Seen::now(s);
        let question = seen.question(s, entry);
        let mut answer = ask(s, &entry.path, claim, move |look| question.answer(look)).await?;
        if seen.still(s) {
            let locations = s.tracked_file_locations.borrow();
            for pin in &mut answer.pins {
                pin.live &= locations
                    .get(&pin.id)
                    .is_some_and(|at| !at.pinned.is_displaced());
            }
            return Ok(answer);
        }
    }
    Err(changed())
}

fn affected(s: &Shell, inside: &Inside) -> Views {
    let seen = Seen::now(s);
    seen.views
        .into_iter()
        .filter_map(|(doc, path)| Some((doc, inside.suffix(&path)?)))
        .collect()
}
// Decided on the UI thread just before dispatch, from a fresh survey. A name
// reused by a replacement must not inherit the original document's permission
// to move.
fn can_mutate(s: &Shell, entry: &Entry, answer: &Answer) -> bool {
    if s.folder_replace.reserves_inside(&entry.path) {
        return false;
    }
    affected(s, &answer.inside).iter().all(|(doc, _)| {
        !doc.gate.busy()
            && doc.path.get().is_some_and(|path| {
                answer.pins.iter().any(|pin| {
                    pin.id == doc.id && pin.live && save_status::same_path(&pin.path, &path)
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
struct FolderPins {
    pins: Vec<Pinned>,
    // The entry is a folder, so its tabs hold nothing until `restore`.
    released: bool,
}
/// The handles themselves. Drop them on a worker, before the folder moves.
type Handles = (Vec<Arc<FileLocation>>, Vec<external_change::Check>);
/// A file of a tab, opened and recognized again on a worker.
struct Again {
    id: u64,
    path: PathBuf,
    pin: Option<FileLocation>,
}
impl FolderPins {
    fn release(s: &Shell, entry: &Entry, answer: &Answer) -> Result<(Self, Handles), String> {
        let pins = answer.pins.clone();
        let mut handles = (vec![], vec![]);
        if entry.folder {
            let mut locations = s.tracked_file_locations.borrow_mut();
            let ready = pins.iter().all(|pin| {
                pin.live
                    && locations
                        .get(&pin.id)
                        .is_some_and(|at| Arc::strong_count(&at.pinned) == 1)
            });
            if !ready {
                return Err(changed());
            }
            let mut checks = s.disk_checks.borrow_mut();
            for pin in &pins {
                handles
                    .0
                    .extend(locations.remove(&pin.id).map(|at| at.pinned));
                handles.1.extend(checks.remove(&pin.id));
            }
        }
        let released = entry.folder;
        Ok((Self { pins, released }, handles))
    }
    /// Open each file where it is now, on a worker. A file that is not the same
    /// one is let go of again right here.
    fn find(pins: &[Pinned], moved: Option<&Path>) -> Vec<Again> {
        pins.iter()
            .map(|pinned| {
                let path = moved.map_or_else(
                    || pinned.path.clone(),
                    |target| beneath(target, &pinned.suffix),
                );
                let pin = FileLocation::pin(&path)
                    .ok()
                    .filter(|pin| pin.identity() == pinned.identity);
                let id = pinned.id;
                Again { id, path, pin }
            })
            .collect()
    }
    /// Hand the files back to their tabs. This only compares what is known.
    fn restore(self, s: &Shell, found: Vec<Again>) -> bool {
        let mut locations = s.tracked_file_locations.borrow_mut();
        let mut complete = true;
        for Again { id, path, pin } in found {
            // A single file keeps its pin while it moves. Replace that one, and
            // none that a tab has got since.
            let expected = if self.released {
                !locations.contains_key(&id)
            } else {
                let before = self.pins.iter().find(|pin| pin.id == id);
                locations
                    .get(&id)
                    .zip(before)
                    .is_some_and(|(at, pin)| at.path == pin.path)
            };
            let Some(pin) = pin.filter(|_| expected) else {
                complete &= !self.released;
                continue;
            };
            let pinned = Arc::new(pin);
            locations.insert(id, TrackedFileLocation { path, pinned });
        }
        complete
    }
}

/// What a worker has found after a move, for everything that is not a tab.
type Identities = HashMap<PathBuf, FileIdentity>;

fn update_paths(
    s: &Rc<Shell>,
    old: &Entry,
    target: &Path,
    before: Views,
    inside: &Inside,
    marks: &Identities,
) {
    super::bookmarks::moved(s, &old.path, target, |path| marks.get(path).copied());
    // Closed tabs hold no handle, so nothing else reports this move to them.
    for entry in s.closed.borrow().iter() {
        if let ClosedTab::Document(doc) = entry
            && let Some(location) = s.closed_file_locations.borrow_mut().get_mut(&doc.id)
            && doc.path.get().as_ref() == Some(&location.path)
            && let Some(suffix) = inside.suffix(&location.path)
        {
            location.path = beneath(target, &suffix);
            location.place = location.path.clone();
            doc.path.set(Some(location.path.clone()));
        }
    }
    // A newly opened tab has its own binding, even if it is a hard link
    // to the moved document. Only the original view set follows this move.
    s.recent
        .update(|paths| paths.retain(|path| inside.suffix(path).is_none()));
    for (doc, suffix) in before {
        let path = beneath(target, &suffix);
        // A file opened under a reused source name while the worker was
        // running must never be rebound to someone else's moved bytes. Only
        // `restore` puts a pin at the new path, after recognizing the file.
        if !s.contains_view(&doc)
            || !s
                .tracked_file_locations
                .borrow()
                .get(&doc.id)
                .is_some_and(|location| location.path == path)
        {
            continue;
        }
        if let Some(large) = &doc.large {
            large.moved_to(path.clone());
        }
        s.bind_saved_path(&doc, &path);
        s.remember(&path);
    }
    s.expanded.update(|paths| {
        for path in paths {
            if let Some(suffix) = inside.suffix(path) {
                *path = beneath(target, &suffix);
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
    if !unmoved(s, &entry, None).await? || !hit.current(s) {
        return Err(changed());
    }
    match action {
        NewFile => {
            let root = hit.root.ok_or_else(changed)?;
            bookshelf_new_file::inline(s, root, entry.path, name).await?;
        }
        NewFolder => {
            let parent = entry.clone();
            perform(move || parent.create_directory(&name))
                .await?
                .map_err(error)?;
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
                let pinned = pinned_file(s, &hit, &entry)?;
                let question = explorer_path(s, &hit, &entry)?;
                let path = ask(s, &entry.path, None, question).await??;
                // Another file may have taken the name in the meantime.
                if pinned_file(s, &hit, &entry)? != pinned {
                    return Err(changed());
                }
                nsh_core::element::reveal_path(path).await?
            }
        }
        Rename | Paste => {
            let (src, parent, name, moving) = if action == Rename {
                let folder = entry.path.parent().ok_or_else(changed)?.to_owned();
                let parent = ask(s, &folder.clone(), None, move |look| {
                    Entry::capture_in(look, &folder, true)
                })
                .await?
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
            let claim = if moving && src.folder {
                let claim = s.await_release(&src.path, src.volume()).await?;
                if !unmoved(s, &src, Some(&claim)).await? {
                    return Err(changed());
                }
                Some(claim)
            } else {
                None
            };
            let answer = if moving {
                Some(survey(s, &src, claim.as_ref()).await?)
            } else {
                None
            };
            // Nothing is awaited between this decision and the dispatch.
            if engaged(s)
                || s.folder_replace.reserves_inside(&dest)
                || save_status::opened_document(s, &dest).is_some()
                || answer.as_ref().is_some_and(|answer| {
                    !can_mutate(s, &src, answer)
                        || s.root
                            .get()
                            .is_some_and(|root| answer.inside.suffix(&root).is_some())
                })
            {
                return Err(changed());
            }
            let original = src.clone();
            let (before, pins, handles) = match &answer {
                Some(answer) => {
                    let before = affected(s, &answer.inside);
                    let (pins, handles) = FolderPins::release(s, &src, answer)?;
                    (before, Some(pins), handles)
                }
                None => (vec![], None, (vec![], vec![])),
            };
            s.modal.set(true);
            let result = {
                let (dest, pinned) = (dest.clone(), pins.as_ref().map(|pins| pins.pins.clone()));
                let marked = if moving {
                    super::bookmarks::marked_paths(s)
                } else {
                    vec![]
                };
                blocking(move || {
                    drop(handles);
                    let moved = src.transfer(&parent, &name, moving);
                    let target = moved.as_deref().ok();
                    let again = FolderPins::find(&pinned.unwrap_or_default(), target);
                    let marks: Identities = marked
                        .iter()
                        .filter_map(|path| {
                            let path = beneath(target?, path.strip_prefix(&src.path).ok()?);
                            let identity = FileIdentity::read(&path).ok()?;
                            Some((path, identity))
                        })
                        .collect();
                    let partial = moved.is_err() && dest.exists();
                    (moved, again, marks, partial)
                })
                .await
            };
            let (result, again, marks, partial) = match result {
                Ok(done) => done,
                Err(error) => {
                    // The worker ended without an answer. Look where things are.
                    let pinned = pins.as_ref().map(|pins| pins.pins.clone());
                    let again =
                        blocking(move || FolderPins::find(&pinned.unwrap_or_default(), None));
                    let again = again.await.unwrap_or_default();
                    let error = std::io::Error::other(error);
                    (Err(error), again, Identities::new(), false)
                }
            };
            s.modal.set(false);
            let restored = pins.is_none_or(|pins| pins.restore(s, again));
            let target = result.map_err(|e| {
                if action == Paste
                    && original.folder
                    && let Some((key, mut message)) = paste_problem(e.kind(), &dest)
                {
                    *title = key;
                    if !moving && e.kind() != std::io::ErrorKind::AlreadyExists && partial {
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
            if let Some(answer) = &answer {
                update_paths(s, &original, &target, before, &answer.inside, &marks);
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
            let answer = survey(s, &entry, None).await?;
            let approved = affected(s, &answer.inside);
            if approved.iter().any(|(d, _)| protected(d)) {
                return Err(tr("files.busy").into());
            }
            if !can_mutate(s, &entry, &answer) {
                return Err(changed());
            }
            let reply = s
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
            if reply.action.as_deref() != Some("recycle") {
                return Ok(());
            }
            if !hit.current(s)
                || hit.is_root()
                || affected(s, &answer.inside)
                    .iter()
                    .any(|(d, _)| protected(d))
            {
                return Err(changed());
            }
            let claim = if entry.folder {
                Some(s.await_release(&entry.path, entry.volume()).await?)
            } else {
                None
            };
            let check = entry.clone();
            blocking(move || check.check_tree())
                .await
                .map_err(|e| e.to_string())?
                .map_err(error)?;
            // The question may have been open for long. Ask the disk again.
            let answer = survey(s, &entry, claim.as_ref()).await?;
            let inside = &answer.inside;
            let live = affected(s, inside);
            if engaged(s)
                || !hit.current(s)
                || !can_mutate(s, &entry, &answer)
                || live.iter().any(|(d, _)| protected(d))
                || !unchanged_views(&live, &approved)
            {
                return Err(changed());
            }
            let pin = entry.clone();
            let path = PathBuf::from(display_path(&entry.path));
            let (pins, handles) = FolderPins::release(s, &entry, &answer)?;
            s.modal.set(true);
            let recycled = match blocking(move || drop(handles)).await {
                Ok(()) => {
                    nsh_platform_windows::recycle_workspace_folder(path, move |p| pin.matches(p))
                        .await
                }
                Err(error) => Err(error.to_string()),
            };
            if let Err(message) = recycled {
                let pinned = pins.pins.clone();
                let again = blocking(move || FolderPins::find(&pinned, None)).await;
                s.modal.set(false);
                pins.restore(s, again.unwrap_or_default());
                return Err(message);
            }
            s.modal.set(false);
            s.recent
                .update(|paths| paths.retain(|p| inside.suffix(p).is_none()));
            let docs = affected(s, inside);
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
                .update(|paths| paths.retain(|p| inside.suffix(p).is_none()));
            session_recovery::checkpoint(s, true);
        }
        Copy | Cut => return Err(changed()),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
