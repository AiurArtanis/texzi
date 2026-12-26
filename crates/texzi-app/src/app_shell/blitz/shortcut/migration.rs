//! A same-path instance or a known portable process is only evidence to wait, never a hotkey owner
//! to evict. Windows alone decides whether the subsequent registration works.
use crate::app_shell::update_native;
use ::windows::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};
use nsh_core::element::timer;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{
        GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenSessionId, TokenStatistics,
    },
    Storage::FileSystem::FILE_SHARE_READ,
    System::Threading::{
        GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
        WaitForSingleObject,
    },
};

// v0.7.0 public texzi-22b7450-win-x64.zip (851A373D…5327EA6F),
// root texzi-app.exe, not the archive, the installer or any same-name image.
const BYTES: u64 = 81_603_584;
const IMAGE: &str = "dce658951445a427a69a986f1bfdc78ac84d31665ec71fb7b03d8c2b93adc442";

pub(in crate::app_shell::blitz) fn login(process: HANDLE) -> Option<(u32, i32, u32)> {
    let mut token = std::ptr::null_mut();
    // SAFETY: query-only token handle is owned on success. Both fixed-size
    // buffers match their token information classes and remain live.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut stats = TOKEN_STATISTICS::default();
        let mut session = 0u32;
        let mut size = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenStatistics,
            (&raw mut stats).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut size,
        ) == 0
            || GetTokenInformation(
                token.as_raw_handle(),
                TokenSessionId,
                (&raw mut session).cast(),
                size_of::<u32>() as u32,
                &mut size,
            ) == 0
        {
            return None;
        }
        Some((
            session,
            stats.AuthenticationId.HighPart,
            stats.AuthenticationId.LowPart,
        ))
    }
}

fn portable(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        || !path.is_absolute()
        || !matches!(parent.join("texzi-install.sha256").try_exists(), Ok(false))
    {
        return false;
    }
    let Ok(mut file) = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
    else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == BYTES)
    {
        return false;
    }
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).is_ok_and(|size| size == BYTES)
        && format!("{:x}", hasher.finalize()) == IMAGE
}

fn image_path(process: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut n = buf.len() as u32;
    // SAFETY: the caller holds the process handle and owns the buffer.
    if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n) } == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..n as usize])))
}

// Waiting never grants ownership: only a new RegisterHotKey can do so.
fn may_wait(path: &Path, current: &Path, installed: bool) -> bool {
    path == current || (installed && portable(path))
}

fn candidate(pid: u32, current: &Path, installed: bool) -> Option<OwnedHandle> {
    // SAFETY: no termination, VM or write rights. The handle pins the
    // exact process while we check its logon and executable and await exit.
    unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if raw.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(raw);
        if login(raw)? != login(GetCurrentProcess())? {
            return None;
        }
        may_wait(&image_path(raw)?, current, installed).then_some(process)
    }
}

fn discover() -> Option<(Vec<OwnedHandle>, bool)> {
    let installed = update_native::installation().is_some();
    // SAFETY: pseudo-handle for our own process.
    let current = image_path(unsafe { GetCurrentProcess() })?;
    // SAFETY: read-only process enumeration; close the snapshot on every
    // normal or error result before doing any file I/O.
    let ids = unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut ids = Vec::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut status = Process32FirstW(snap, &mut entry);
        while status.is_ok() {
            let n = entry
                .szExeFile
                .iter()
                .position(|&v| v == 0)
                .unwrap_or(entry.szExeFile.len());
            if entry.th32ProcessID != std::process::id()
                && String::from_utf16_lossy(&entry.szExeFile[..n])
                    .eq_ignore_ascii_case("texzi-app.exe")
            {
                ids.push(entry.th32ProcessID);
            }
            status = Process32NextW(snap, &mut entry);
        }
        let _ = CloseHandle(snap);
        if status.err()?.code() != ERROR_NO_MORE_FILES.to_hresult() || ids.len() > 8 {
            return None;
        }
        ids
    };
    let processes = ids
        .into_iter()
        .map(|pid| candidate(pid, &current, installed))
        .collect::<Option<Vec<_>>>()?;
    Some((processes, installed))
}

pub(super) async fn after_exit(active: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    let (tx, rx) = tokio::sync::oneshot::channel();
    if std::thread::Builder::new()
        .name("texzi-blitz-handoff".into())
        .spawn(move || {
            let _ = tx.send(discover());
        })
        .is_err()
    {
        return false;
    }
    let Ok(snapshot) = rx.await else { return false };
    wait_snapshot(
        snapshot,
        active,
        || update_native::installation().is_some(),
        started,
    )
    .await
}

pub(super) async fn wait_snapshot(
    snapshot: Option<(Vec<OwnedHandle>, bool)>,
    active: impl Fn() -> bool,
    installed_now: impl Fn() -> bool,
    started: Instant,
) -> bool {
    let Some((processes, installed)) = snapshot else {
        return false;
    };
    // A normal empty snapshot can mean the old owner exited between
    // ERROR_HOTKEY_ALREADY_REGISTERED and enumeration. Give it the same
    // one-shot grace as a clean exit. An unreadable candidate returned None.
    while active() && started.elapsed() < Duration::from_secs(120) {
        let mut all_done = true;
        for process in &processes {
            // SAFETY: zero-time probe on the exact retained handle.
            unsafe {
                match WaitForSingleObject(process.as_raw_handle(), 0) {
                    WAIT_TIMEOUT => all_done = false,
                    WAIT_OBJECT_0 => {
                        let mut code = 0;
                        if GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0 || code != 0
                        {
                            return false;
                        }
                    }
                    _ => return false,
                }
            }
        }
        if all_done {
            // Let the shared preferences watcher observe a concurrent Clear.
            timer(super::RETRY_SHORTCUT_INTERVAL).await;
            return active() && installed_now() == installed;
        }
        timer(Duration::from_secs(1)).await;
    }
    false
}

#[test]
fn same_install_or_portable_path_can_wait_but_a_namesake_cannot() {
    let own = Path::new(r"D:\Texzi\texzi-app.exe");
    for installed in [false, true] {
        assert!(may_wait(own, own, installed));
        assert!(!may_wait(Path::new("other/texzi-app.exe"), own, installed));
    }
}
