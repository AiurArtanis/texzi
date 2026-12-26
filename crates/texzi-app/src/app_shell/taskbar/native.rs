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
    let mut previous = None;
    let mut last = None;
    for event in rx {
        let (options, opened, clear) = match event {
            Event::Configure(options) => {
                if previous == Some(options) {
                    continue;
                }
                let clear = previous.is_some_and(|o: Options| o.history) && !options.history;
                previous = Some(options);
                last = None;
                (options, None, clear)
            }
            Event::Open(path, folder) => {
                let Some(options) = previous.filter(|o| o.history) else {
                    continue;
                };
                let Some(path) = local(&path) else { continue };
                let item = Item { path, folder };
                if last.as_ref() == Some(&item) || !item.exists() {
                    continue;
                }
                last = Some(item.clone());
                (options, Some(item), false)
            }
        };
        if let Err(error) = publish(instance, options, opened, clear) {
            last = None;
            log::warn!("Jump List update failed ({:?})", error.code());
        }
    }
    // SAFETY: all interfaces in publish have gone out of scope.
    unsafe { CoUninitialize() }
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
