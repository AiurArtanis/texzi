//! Local rendezvous only. A live, authenticated pipe binds one hover to one
//! release. Neither text nor paths are sent here; the normal Offer owns them.
use super::*;
use std::{
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
#[cfg(not(test))]
use windows_sys::Win32::{
    Foundation::POINT,
    UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        WindowFromPoint,
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_STATISTICS, TokenIntegrityLevel, TokenSessionId,
        TokenStatistics,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::*,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
    },
};

fn name(pid: u32, hwnd: usize) -> String {
    format!(r"\\.\pipe\texzi.tab.v1.{pid}.{hwnd}")
}

fn login(process: HANDLE) -> Option<(u32, i32, u32)> {
    let mut token = null_mut();
    // SAFETY: all output buffers have the required alignment and fixed sizes;
    // SID storage is owned by label until the final read.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let h = token.as_raw_handle();
        let mut stats = TOKEN_STATISTICS::default();
        let mut session = 0u32;
        let mut label = [0usize; 32];
        let mut size = 0;
        if GetTokenInformation(
            h,
            TokenStatistics,
            (&raw mut stats).cast(),
            size_of_val(&stats) as u32,
            &mut size,
        ) == 0
            || GetTokenInformation(h, TokenSessionId, (&raw mut session).cast(), 4, &mut size) == 0
            || GetTokenInformation(
                h,
                TokenIntegrityLevel,
                label.as_mut_ptr().cast(),
                size_of_val(&label) as u32,
                &mut size,
            ) == 0
            || session == 0
        {
            return None;
        }
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if IsValidSid(sid) == 0 {
            return None;
        }
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        if *GetSidSubAuthority(sid, last.into()) != 0x2000 {
            return None;
        }
        Some((
            session,
            stats.AuthenticationId.HighPart,
            stats.AuthenticationId.LowPart,
        ))
    }
}

fn image(h: HANDLE) -> Option<Vec<u16>> {
    let mut path = vec![0u16; 32768];
    let mut n = path.len() as u32;
    // SAFETY: capacity passed in UTF-16 code units.
    if unsafe { QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n) } == 0 {
        return None;
    }
    path.truncate(n as usize);
    Some(path)
}

fn pin(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    // SAFETY: query and liveness only. The peer cannot reuse a pinned PID.
    let h = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if h.is_null() {
        return None;
    }
    Some(unsafe { OwnedHandle::from_raw_handle(h) })
}

fn authorized(handle: &OwnedHandle) -> bool {
    let peer = handle.as_raw_handle();
    // SAFETY: the pseudo-handle only denotes this process.
    let this = unsafe { GetCurrentProcess() };
    login(this).is_some_and(|l| login(peer) == Some(l))
        && image(this).is_some_and(|i| image(peer) == Some(i))
        && unsafe { WaitForSingleObject(peer, 0) } == WAIT_TIMEOUT
}

#[cfg(test)]
fn owner(hwnd: usize) -> u32 {
    hwnd as u32
}

#[cfg(not(test))]
fn owner(hwnd: usize) -> u32 {
    let mut pid = 0;
    // SAFETY: no messages sent and no window data retained.
    unsafe { GetWindowThreadProcessId(hwnd as _, &mut pid) };
    pid
}

#[cfg(test)]
pub(super) fn under_pointer() -> Option<usize> {
    Some(
        std::env::var("TEXZI_TEST_TAB_RECEIVER")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(std::process::id() as usize),
    )
}

#[cfg(not(test))]
pub(super) fn under_pointer() -> Option<usize> {
    let mut p = POINT::default();
    // SAFETY: screen-space hit test keeps negative monitor coordinates intact.
    unsafe {
        if GetCursorPos(&mut p) == 0 {
            return None;
        }
        let w = GetAncestor(WindowFromPoint(p), GA_ROOT);
        (IsWindowVisible(w) != 0 && IsIconic(w) == 0).then_some(w as usize)
    }
}

pub(in crate::app_shell) struct Channel {
    file: File,
    _peer: OwnedHandle,
    _lease: Option<std::sync::mpsc::Sender<()>>,
}

impl Channel {
    // Only an explicit peer disconnect proves this receiver has relinquished
    // its lease. Other I/O errors stop the transfer but cannot authorize
    // removing its markers, particularly a final decision.
    pub(super) fn disconnected(&self) -> io::Result<bool> {
        use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED};
        match self.available() {
            Ok(_) => Ok(false),
            Err(error)
                if matches!(
                    error.raw_os_error().map(|e| e as u32),
                    Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED)
                ) =>
            {
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn available(&self) -> io::Result<usize> {
        let mut bytes = 0;
        // SAFETY: query only the pipe's queued byte count. There is a single reader.
        if unsafe {
            PeekNamedPipe(
                self.file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut bytes,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(bytes as usize)
    }
    pub(super) fn read<const N: usize>(&mut self) -> io::Result<Option<[u8; N]>> {
        if self.available()? < N {
            return Ok(None);
        }
        let mut bytes = [0; N];
        self.file.read_exact(&mut bytes)?;
        Ok(Some(bytes))
    }
    pub(super) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)
    }
}

pub(super) enum Hit {
    Outside,
    Refused,
    Connected(Channel),
}

pub(super) fn connect(hwnd: usize, settings: bool) -> Hit {
    let pid = owner(hwnd);
    let Some(peer) = pin(pid) else {
        return Hit::Outside;
    };
    // A different build at a different path cannot take a tab. Do not silently
    // start a third instance on a recognized but unavailable Texzi window.
    let Some(path) = image(peer.as_raw_handle()) else {
        return Hit::Outside;
    };
    let path = PathBuf::from(std::ffi::OsString::from_wide(&path));
    if !std::env::current_exe().is_ok_and(|exe| exe.file_name() == path.file_name()) {
        return Hit::Outside;
    }
    if !authorized(&peer) {
        return Hit::Refused;
    }
    let Ok(file) = File::options()
        .read(true)
        .write(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(name(pid, hwnd))
    else {
        return Hit::Refused;
    };
    let mut server = 0;
    // SAFETY: the OS, not the remote message, supplies both endpoint PIDs.
    if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut server) } == 0
        || server != pid
        || owner(hwnd) != pid
    {
        return Hit::Refused;
    }
    let mut channel = Channel {
        file,
        _peer: peer,
        _lease: None,
    };
    if channel.write(&[u8::from(settings)]).is_err() {
        return Hit::Refused;
    }
    Hit::Connected(channel)
}

// One passive listener per application process. No timer, window enumeration
// or background polling when there is no drag. The receiver owns the channel
// until the transaction finishes, so a second drag cannot replace its offer.
pub(super) fn listen(hwnd: usize) -> tokio::sync::mpsc::Receiver<Channel> {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let _ = std::thread::Builder::new()
        .name("tab-drop".into())
        .spawn(move || {
            let pid = std::process::id();
            let path: Vec<_> = name(pid, hwnd).encode_utf16().chain([0]).collect();
            // SAFETY: terminated local name, default creator DACL and local-only
            // clients. A prior owner of this pipe name disables the endpoint.
            let h = unsafe {
                CreateNamedPipeW(
                    path.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    512,
                    512,
                    0,
                    null(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return;
            }
            let file = unsafe { File::from_raw_handle(h) };
            while !tx.is_closed() && owner(hwnd) == pid {
                let h = file.as_raw_handle();
                // SAFETY: only this listener connects and disconnects. The UI is
                // the sole reader while the cloned endpoint is outstanding.
                if unsafe { ConnectNamedPipe(h, null_mut()) } != 0
                    || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED
                {
                    let mut client = 0;
                    if unsafe { GetNamedPipeClientProcessId(h, &mut client) } != 0
                        && let Some(peer) = pin(client)
                        && authorized(&peer)
                        && let Ok(clone) = file.try_clone()
                    {
                        let (lease, released) = std::sync::mpsc::channel();
                        let channel = Channel {
                            file: clone,
                            _peer: peer,
                            _lease: Some(lease),
                        };
                        if tx.blocking_send(channel).is_err() {
                            break;
                        }
                        // The UI must finish this exact drag before reusing the instance.
                        let _ = released.recv();
                    }
                }
                unsafe { DisconnectNamedPipe(h) };
            }
        });
    rx
}
