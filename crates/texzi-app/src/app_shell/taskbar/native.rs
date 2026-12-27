//! All Shell objects are created, used and dropped on this STA. No UI thread
//! waits for the Shell or accesses a previous installation's destinations.
use super::*;
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, PROPERTYKEY},
        Storage::FileSystem::GetDriveTypeW,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
                StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            ADLT_RECENT, ApplicationDestinations, ApplicationDocumentLists,
            Common::{IObjectArray, IObjectCollection},
            DestinationList, EnumerableObjectCollection, IApplicationDestinations,
            IApplicationDocumentLists, ICustomDestinationList, IShellLinkW,
            PropertiesSystem::IPropertyStore,
            REST_NORECENTDOCSHISTORY, REST_NORECENTDOCSMENU, SHARD_APPIDINFOLINK,
            SHAddToRecentDocs, SHRestricted, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface, Result},
};

const TITLE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
    pid: 2,
};

pub(super) fn run(instance: &Instance, rx: mpsc::Receiver<Event>) {
    // SAFETY: a dedicated thread with no other COM apartment.
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
        return;
    }
    let mut state = Publication::default();
    for event in rx {
        if let Err(error) = state.handle(event, &instance.id, |options, item, clear| {
            publish(instance, options, item, clear)
        }) {
            log::warn!("Jump List update failed ({:?})", error.code());
        }
    }
    // SAFETY: all interfaces in publish have gone out of scope.
    unsafe { CoUninitialize() }
}

// Only successful publications enable Open events. A failed opt-out
// invalidates the old configuration immediately and survives a quick opt-in.
#[derive(Default)]
struct Publication {
    published: Option<Options>,
    clear_pending: bool,
    cleared: Option<u64>,
    last: Option<Item>,
}

impl Publication {
    fn handle(
        &mut self,
        event: Event,
        id: &str,
        mut send: impl FnMut(Options, Option<Item>, bool) -> Result<()>,
    ) -> Result<()> {
        match event {
            Event::Configure(options, reset) => {
                let reset = reset.filter(|r| Some(r.epoch) != self.cleared);
                if reset.is_none() && self.published == Some(options) {
                    return Ok(());
                }
                let was_off = self.published.take().is_some_and(|old| !old.history);
                self.last = None;
                // On restart with history disabled, the previous process may
                // have exited before its STA completed the cleanup.
                self.clear_pending |= reset.is_some() || (!options.history && !was_off);
                if self.clear_pending {
                    let tasks = Options {
                        history: false,
                        ..options
                    };
                    send(tasks, None, true)?;
                    if let Some(reset) = reset {
                        if let Err(error) = reset.complete(id) {
                            log::warn!(
                                "Jump List cleanup acknowledgement failed ({:?})",
                                error.kind()
                            );
                            return Ok(());
                        }
                        self.cleared = Some(reset.epoch);
                    }
                    self.clear_pending = false;
                    self.published = Some(tasks);
                }
                if self.published != Some(options) {
                    send(options, None, false)?;
                    self.published = Some(options);
                }
            }
            Event::Open(path, folder) => {
                let Some(options) = self.published.filter(|o| o.history) else {
                    return Ok(());
                };
                let Some(path) = local(&path) else {
                    return Ok(());
                };
                let item = Item { path, folder };
                if self.last.as_ref() != Some(&item) && item.exists() {
                    self.last = None;
                    send(options, Some(item.clone()), false)?;
                    self.last = Some(item);
                }
            }
        }
        Ok(())
    }
}

#[test]
fn history_is_not_republished_until_the_disabled_list_commits() {
    let on = Options {
        history: true,
        labels: ["a"; 4],
    };
    let off = Options {
        history: false,
        ..on
    };
    let mut state = Publication::default();
    let mut calls = Vec::new();
    let mut run = |state: &mut Publication, options, fail| {
        state.handle(
            Event::Configure(options, None),
            "fixture",
            |next, item, clear| {
                assert!(item.is_none());
                calls.push((next.history, clear));
                if fail {
                    assert!(clear && !next.history);
                    return Err(E_ACCESSDENIED.into());
                }
                Ok(())
            },
        )
    };
    run(&mut state, on, false).unwrap();
    assert!(run(&mut state, off, true).is_err());
    assert!(state.published.is_none() && state.clear_pending);
    assert!(run(&mut state, on, true).is_err());
    assert!(state.published.is_none() && state.clear_pending);
    run(&mut state, on, false).unwrap();
    run(&mut state, on, false).unwrap();
    assert!(run(&mut state, off, true).is_err());
    run(&mut state, off, false).unwrap();
    let mut restarted = Publication::default();
    run(&mut restarted, off, false).unwrap();
    run(&mut restarted, off, false).unwrap();
    run(
        &mut restarted,
        Options {
            labels: ["b"; 4],
            ..off
        },
        false,
    )
    .unwrap();
    let clear = (false, true);
    let show = (true, false);
    assert_eq!(
        calls,
        [
            show,
            clear,
            clear,
            clear,
            show,
            clear,
            clear,
            clear,
            (false, false)
        ]
    );
}

fn make_link(instance: &Instance, args: &str, title: &str) -> Result<IShellLinkW> {
    let exe = HSTRING::from(instance.exe.as_str());
    let arguments = HSTRING::from(format!("{PREFIX}{} {args}", instance.id));
    // SAFETY: all strings live through their calls, the property store copies
    // the converted title, and PROPVARIANT frees its own allocation.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&exe)?;
        link.SetArguments(&arguments)?;
        link.SetIconLocation(&exe, 0)?;
        let store: IPropertyStore = link.cast()?;
        let mut value = PROPVARIANT::default();
        PropVariantChangeType(
            &mut value,
            &PROPVARIANT::from(title),
            PVCHF_DEFAULT,
            VT_LPWSTR,
        )?;
        store.SetValue(&TITLE, &value)?;
        store.Commit()?;
        Ok(link)
    }
}

fn submit(instance: &Instance, id: &HSTRING, item: &Item) -> Result<()> {
    let link = make_link(instance, &item.args(), &item.path)?;
    // SHARDAPPIDINFOLINK is a packed pair of borrowed pointers. The generated
    // header aliases IShellLinkA, while the actual object and arguments here
    // use the wide interface throughout.
    let info = [link.as_raw().cast_const(), id.as_ptr().cast()];
    // SAFETY: link and id own both pointers until this synchronous call ends.
    unsafe { SHAddToRecentDocs(SHARD_APPIDINFOLINK.0 as u32, Some(info.as_ptr().cast())) }
    Ok(())
}

fn read(instance: &Instance, link: &IShellLinkW) -> Option<Item> {
    let mut path = [0u16; 260];
    let mut args = [0u16; 512];
    // SAFETY: both buffers are writable and length checked by windows-rs.
    unsafe {
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        link.GetArguments(&mut args).ok()?;
    }
    let decode = |b: &[u16]| String::from_utf16(&b[..b.iter().position(|c| *c == 0)?]).ok();
    if decode(&path)? != instance.exe {
        return None;
    }
    Item::parse(decode(&args)?.strip_prefix(&format!("{PREFIX}{} ", instance.id))?)
}

fn recent(
    instance: &Instance,
    id: &HSTRING,
    removed: &IObjectArray,
    limit: u32,
) -> Result<Vec<Item>> {
    // SAFETY: these interfaces are all local to this STA. Never reuse a
    // serialized link as an action; read the narrow grammar and recreate it.
    unsafe {
        let history: IApplicationDestinations =
            CoCreateInstance(&ApplicationDestinations, None, CLSCTX_INPROC_SERVER)?;
        history.SetAppID(id)?;
        let mut blocked = Vec::new();
        for i in 0..removed.GetCount()? {
            let link: IShellLinkW = removed.GetAt(i)?;
            if let Some(item) = read(instance, &link) {
                history.RemoveDestination(&link)?;
                blocked.push(item);
            }
        }
        let lists: IApplicationDocumentLists =
            CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
        lists.SetAppID(id)?;
        let list: IObjectArray = lists.GetList(ADLT_RECENT, 64)?;
        let mut items = Vec::new();
        for i in 0..list.GetCount()? {
            if items.len() >= limit.min(20) as usize {
                break;
            }
            let Ok(link) = list.GetAt::<IShellLinkW>(i) else {
                continue;
            };
            let Some(item) = read(instance, &link) else {
                continue;
            };
            if !blocked.contains(&item) && !items.contains(&item) && item.exists() {
                items.push(item);
            }
        }
        Ok(items)
    }
}

fn publish(instance: &Instance, options: Options, opened: Option<Item>, clear: bool) -> Result<()> {
    let id = HSTRING::from(instance.id.as_str());
    // SAFETY: STA-local interfaces. No globally scoped history operation.
    let list: ICustomDestinationList =
        unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)? };
    unsafe { list.SetAppID(&id)? }
    if clear {
        unsafe {
            let history: IApplicationDestinations =
                CoCreateInstance(&ApplicationDestinations, None, CLSCTX_INPROC_SERVER)?;
            history.SetAppID(&id)?;
            history.RemoveAllDestinations()?;
        }
    }
    // Policy can change while the app is open. Windows additionally applies
    // the user's history toggle when recording and appending destinations.
    let show = options.history
        && unsafe {
            SHRestricted(REST_NORECENTDOCSHISTORY) == 0 && SHRestricted(REST_NORECENTDOCSMENU) == 0
        };
    if show && let Some(item) = opened {
        submit(instance, &id, &item)?
    }
    let mut limit = 0;
    let removed: IObjectArray = unsafe { list.BeginList(&mut limit)? };
    let build = || -> Result<()> {
        let [window, blitz, files, folders] = options.labels;
        // SAFETY: ownership stays on this thread; AddObject takes a reference.
        unsafe {
            let tasks: IObjectCollection =
                CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            tasks.AddObject(&make_link(instance, workspace::NEW_WINDOW, window)?)?;
            tasks.AddObject(&make_link(instance, BLITZ, blitz)?)?;
            list.AddUserTasks(&tasks)?;
            if show {
                // Do not commit away a removal that we failed to account for.
                let items = match recent(instance, &id, &removed, limit) {
                    Ok(items) => items,
                    Err(e) if e.code() == E_ACCESSDENIED => Vec::new(),
                    Err(_) if removed.GetCount()? == 0 => Vec::new(),
                    Err(e) => return Err(e),
                };
                for (folder, label) in [(false, files), (true, folders)] {
                    let category: IObjectCollection =
                        CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
                    for item in items.iter().filter(|i| i.folder == folder) {
                        category.AddObject(&make_link(instance, &item.args(), &item.path)?)?;
                    }
                    if category.GetCount()? > 0
                        && let Err(e) = list.AppendCategory(&HSTRING::from(label), &category)
                    {
                        if e.code() == E_ACCESSDENIED {
                            break;
                        }
                        return Err(e);
                    }
                }
            }
            list.CommitList()
        }
    };
    let result = build();
    if result.is_err() {
        // SAFETY: BeginList succeeded, the transaction has not committed.
        let _ = unsafe { list.AbortList() };
    }
    result
}

pub(super) fn local_drive(path: &str) -> bool {
    // SAFETY: local() checked the ASCII drive prefix and root separator.
    matches!(unsafe { GetDriveTypeW(&HSTRING::from(&path[..3])) }, 2 | 3)
}
