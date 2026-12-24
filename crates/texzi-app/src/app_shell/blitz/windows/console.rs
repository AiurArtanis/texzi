//! A classic console HWND can report the client process/thread instead of
//! the UIA provider's process. Never attach, change modes or read its buffer.
use super::super::shortcut::migration::login;
use super::*;
use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, GetLastError};

fn decoded_host(client: u32, status: i32, bytes: u32, value: usize) -> Option<u32> {
    let host = u32::try_from(value & !3usize).ok()?;
    (status == 0 && bytes as usize == size_of::<usize>() && host != 0 && host != client)
        .then_some(host)
}

fn host_of(client: &ProcessIdentity) -> Option<u32> {
    use nsh_platform_windows::windows::{
        Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        core::{s, w},
    };
    type Query = unsafe extern "system" fn(HANDLE, i32, *mut usize, u32, *mut u32) -> i32;
    // SAFETY: ntdll is already loaded. Resolve this optional query at runtime;
    // ProcessConsoleHostProcess (49) returns one pointer-sized value. Require
    // the exact returned size. No other information class or access fallback.
    unsafe {
        let module = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let address = GetProcAddress(module, s!("NtQueryInformationProcess"))?;
        let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(address);
        let mut value = 0usize;
        let mut bytes = 0;
        let status = query(
            client.handle.as_raw_handle(),
            49,
            &mut value,
            size_of::<usize>() as u32,
            &mut bytes,
        );
        decoded_host(client.pid, status, bytes, value)
    }
}

pub(super) fn pin(client: &ProcessIdentity) -> Option<ProcessIdentity> {
    let pid = host_of(client)?;
    let handle = Arc::new(pin_process(pid)?);
    let created = process_creation(&handle)?;
    // SAFETY: borrowed process pseudo-handle and two pinned handles.
    let session = login(unsafe { GetCurrentProcess() })?;
    (pid != std::process::id()
        && process_alive(&handle)
        && process_alive(&client.handle)
        && login(client.handle.as_raw_handle())? == session
        && login(handle.as_raw_handle())? == session
        && integrity_of(&handle) == Some(0x2000)
        && integrity_of(&client.handle) == Some(0x2000)
        && host_of(client)? == pid)
        .then_some(ProcessIdentity {
            pid,
            handle,
            created,
        })
}

pub(super) fn bound(source: &ShortcutSource) -> bool {
    let Some(provider) = source.console_pid else {
        return !source.focus.mapped;
    };
    let Some(client) = source
        .processes
        .iter()
        .find(|p| p.pid == source.focus.root.pid)
    else {
        return false;
    };
    source.focus.mapped
        && source.processes.iter().any(|p| p.pid == provider)
        && source
            .processes
            .iter()
            .all(|p| process_alive(&p.handle) && process_creation(&p.handle) == Some(p.created))
        && host_of(client) == Some(provider)
}

fn idle(hwnd: HWND, info: &GUITHREADINFO) -> bool {
    info.hwndActive == hwnd
        && info.hwndFocus == hwnd
        && !hwnd.is_null()
        && info.hwndCapture.is_null()
        && info.hwndMenuOwner.is_null()
        && info.hwndMoveSize.is_null()
        && info.flags & 0x1e == 0
        && (info.hwndCaret.is_null() || info.hwndCaret == hwnd)
}

pub(super) fn queue(root: WindowIdentity) -> Option<(GUITHREADINFO, bool)> {
    let hwnd = root.hwnd as HWND;
    if let Some(info) = gui_thread(root.thread) {
        return Some((info, false));
    }
    let mut class = [0u16; 32];
    // SAFETY: check only the previously identified foreground window. A
    // foreground queue must never stand in for an arbitrary failed thread.
    unsafe {
        if GetLastError() != ERROR_INVALID_PARAMETER
            || foreground() != hwnd
            || IsWindowVisible(hwnd) == 0
            || GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_DISABLED != 0
            || WindowIdentity::read(hwnd)? != root
        {
            return None;
        }
        let count = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if count <= 0
            || !class[..count as usize]
                .iter()
                .copied()
                .eq("ConsoleWindowClass".encode_utf16())
            || foreground() != hwnd
        {
            return None;
        }
    }
    let info = gui_thread(0)?;
    (idle(hwnd, &info) && WindowIdentity::read(hwnd)? == root && foreground() == hwnd)
        .then_some((info, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_exact_console_binding_and_reject_unknown_results() {
        let bytes = size_of::<usize>() as u32;
        for flags in 0..4 {
            assert_eq!(decoded_host(12, 0, bytes, 20 | flags), Some(20));
        }
        for (status, length, raw) in [
            (-1, bytes, 20),
            (1, bytes, 20),
            (0, 0, 20),
            (0, bytes, 15),
            (0, bytes, 3),
            (0, bytes, usize::MAX),
        ] {
            assert_eq!(decoded_host(12, status, length, raw), None);
        }
    }
    #[test]
    fn foreground_query_rejects_a_different_or_busy_input_queue() {
        let h = 10usize as HWND;
        let other = 11usize as HWND;
        let ready = GUITHREADINFO {
            hwndActive: h,
            hwndFocus: h,
            ..Default::default()
        };
        assert!(idle(h, &ready));
        for info in [
            GUITHREADINFO {
                hwndActive: other,
                ..ready
            },
            GUITHREADINFO {
                hwndFocus: other,
                ..ready
            },
            GUITHREADINFO {
                hwndCapture: other,
                ..ready
            },
            GUITHREADINFO {
                hwndMoveSize: h,
                ..ready
            },
            GUITHREADINFO {
                hwndMenuOwner: h,
                ..ready
            },
            GUITHREADINFO {
                flags: 0x10,
                ..ready
            },
            GUITHREADINFO {
                hwndCaret: other,
                ..ready
            },
        ] {
            assert!(!idle(h, &info));
        }
    }
}
