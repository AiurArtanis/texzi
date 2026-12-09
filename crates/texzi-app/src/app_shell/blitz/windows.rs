//! Write-back to a captured standard Win32 Edit control. No synthetic keys
//! or clipboard writes are used. Other providers can keep the draft for Copy.

use std::{
    mem::{MaybeUninit, size_of},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::Arc,
};

use nsh_core::desktop::DisplayId;
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, WAIT_TIMEOUT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
    },
    UI::{
        Controls::{EM_GETLIMITTEXT, EM_GETPASSWORDCHAR, EM_GETSEL, EM_REPLACESEL},
        WindowsAndMessaging::{
            ES_LOWERCASE, ES_MULTILINE, ES_NUMBER, ES_PASSWORD, ES_READONLY, ES_UPPERCASE, GA_ROOT,
            GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUITHREADINFO, GWL_STYLE,
            GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongPtrW,
            GetWindowTextW, GetWindowThreadProcessId, IsWindowUnicode, IsWindowVisible,
            SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW,
            SetForegroundWindow, WM_GETTEXTLENGTH, WS_DISABLED,
        },
    },
};

const TIMEOUT_MS: u32 = 180;

#[derive(Clone)]
pub(super) struct Target {
    window: usize,
    edit: usize,
    thread: u32,
    pid: u32,
    process: Arc<OwnedHandle>,
    facts: EditFacts,
    integrity: u32,
    caption: Arc<str>,
    display: Option<DisplayId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EditFacts {
    caret: usize,
    length: usize,
    capacity: usize,
    multiline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InsertError {
    NotDelivered,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetFocus {
    Waiting,
    Ready,
    Changed,
}

impl Target {
    pub(super) fn capture(window: usize, display: Option<DisplayId>) -> Option<Self> {
        let window = window as HWND;
        let (thread, pid) = thread_process(window)?;
        if pid == std::process::id() {
            return None;
        }
        let focus = gui_thread(thread)?;
        let edit = focus.hwndFocus;
        // Initial focus and the live caret must point to the actual Edit.
        if focus.hwndActive != window || focus.hwndCaret != edit || !usable_focus(&focus) {
            return None;
        }
        verify_window(window, edit, thread, pid)?;
        let process = pin_process(pid)?;
        // SAFETY: GetCurrentProcess supplies a non-owning pseudo-handle.
        let integrity = integrity(unsafe { GetCurrentProcess() })?;
        if integrity_of(&process)? != integrity {
            return None;
        }
        let facts = edit_facts(edit)?;
        let caption = process_name(&process)
            .map(|name| format!("回填目标：{name}"))
            .unwrap_or_else(|| "回填目标：原输入框".to_owned());
        (foreground() == window && gui_thread(thread)?.hwndFocus == edit).then(|| Self {
            window: window as usize,
            edit: edit as usize,
            thread,
            pid,
            process: Arc::new(process),
            facts,
            integrity,
            caption: caption.into(),
            display,
        })
    }

    pub(super) fn caption(&self) -> &str {
        &self.caption
    }

    pub(super) fn display(&self) -> Option<DisplayId> {
        self.display
    }

    pub(super) fn insert(&self, origin: usize, text: &str) -> Result<(), InsertError> {
        let edit = self.edit as HWND;
        let not_sent = InsertError::NotDelivered;
        if !is_blitz(origin as HWND) || !self.has_focus() {
            return Err(not_sent);
        }
        let payload = replacement(text, self.facts).ok_or(not_sent)?;
        if edit_facts(edit) != Some(self.facts) || !self.has_focus() {
            return Err(not_sent);
        }

        // EM_REPLACESEL is a system-range message. User32 marshals its
        // terminated Unicode buffer to the identified Edit process. The
        // buffer stays live for the entire synchronous bounded dispatch.
        message(edit, EM_REPLACESEL, 1, payload.as_ptr() as isize)
            .ok_or(InsertError::Unconfirmed)?;
        let inserted = payload.len() - 1;
        let expected = self.facts.caret + inserted;
        if selection(edit) != Some((expected, expected))
            || message(edit, WM_GETTEXTLENGTH, 0, 0) != Some(self.facts.length + inserted)
        {
            return Err(InsertError::Unconfirmed);
        }
        Ok(())
    }

    pub(super) fn request_focus(&self, origin: usize) -> bool {
        let origin = origin as HWND;
        if !self.verify_identity() || !is_blitz(origin) || foreground() != origin {
            return false;
        }
        // This user-initiated request is made only while this draft is in front.
        unsafe { SetForegroundWindow(self.window as HWND) != 0 }
    }

    pub(super) fn has_focus(&self) -> bool {
        self.focus_state(None) == TargetFocus::Ready
    }

    pub(super) fn focus_state(&self, origin: Option<usize>) -> TargetFocus {
        if !self.verify_identity() {
            return TargetFocus::Changed;
        }
        let window = self.window as HWND;
        let edit = self.edit as HWND;
        let active = foreground();
        if active != window {
            return if origin == Some(active as usize) && is_blitz(active) {
                TargetFocus::Waiting
            } else {
                TargetFocus::Changed
            };
        }
        let Some(focus) = gui_thread(self.thread) else {
            return TargetFocus::Changed;
        };
        if foreground() != window {
            return TargetFocus::Changed;
        }
        classify_edit_focus(window, edit, &focus, origin.is_some())
    }

    fn verify_identity(&self) -> bool {
        process_alive(&self.process)
            && integrity_of(&self.process) == Some(self.integrity)
            && verify_window(
                self.window as HWND,
                self.edit as HWND,
                self.thread,
                self.pid,
            )
            .is_some()
    }
}

fn classify_edit_focus(
    window: HWND,
    edit: HWND,
    focus: &GUITHREADINFO,
    returning: bool,
) -> TargetFocus {
    if focus.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) != 0
        || (!focus.hwndCaret.is_null() && focus.hwndCaret != edit)
    {
        return TargetFocus::Changed;
    }
    // The window may receive WM_SETFOCUS before it restores its Edit child.
    if returning
        && focus.hwndActive == window
        && focus.hwndFocus == window
        && focus.hwndCaret.is_null()
    {
        return TargetFocus::Waiting;
    }
    if !focus.hwndFocus.is_null() && focus.hwndFocus != edit {
        return TargetFocus::Changed;
    }
    if focus.hwndActive == window && focus.hwndFocus == edit && focus.hwndCaret == edit {
        TargetFocus::Ready
    } else {
        TargetFocus::Waiting
    }
}

pub(super) fn active_blitz() -> Option<usize> {
    let window = foreground();
    is_blitz(window).then_some(window as usize)
}

pub(super) fn foreground_window() -> usize {
    foreground() as usize
}

fn is_blitz(window: HWND) -> bool {
    if thread_process(window).is_none_or(|(_, pid)| pid != std::process::id()) {
        return false;
    }
    let mut title = [0u16; 16];
    // SAFETY: The buffer is writable and we only ask for our own title.
    let count = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    count > 0
        && title[..count as usize]
            .iter()
            .copied()
            .eq("闪写".encode_utf16())
}

fn foreground() -> HWND {
    // SAFETY: No parameters or retained resources.
    unsafe { GetForegroundWindow() }
}

fn thread_process(window: HWND) -> Option<(u32, u32)> {
    let mut pid = 0;
    // SAFETY: pid is an initialized writable integer.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut pid) };
    (thread != 0 && pid != 0).then_some((thread, pid))
}

fn gui_thread(thread: u32) -> Option<GUITHREADINFO> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is initialized and sized as required by GetGUIThreadInfo.
    (unsafe { GetGUIThreadInfo(thread, &mut info) } != 0).then_some(info)
}

fn usable_focus(focus: &GUITHREADINFO) -> bool {
    !focus.hwndFocus.is_null()
        && focus.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) == 0
}

fn verify_window(window: HWND, edit: HWND, thread: u32, pid: u32) -> Option<()> {
    if thread_process(edit) != Some((thread, pid)) || thread_process(window) != Some((thread, pid))
    {
        return None;
    }
    // SAFETY: These APIs accept a possibly invalid HWND and fail safely.
    if unsafe {
        GetAncestor(edit, GA_ROOT) != window
            || IsWindowUnicode(edit) == 0
            || IsWindowVisible(edit) == 0
            || IsWindowVisible(window) == 0
            || GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_DISABLED != 0
    } {
        return None;
    }
    let mut class = [0u16; 16];
    // SAFETY: The buffer provides the reported number of writable code units.
    let count = unsafe { GetClassNameW(edit, class.as_mut_ptr(), class.len() as i32) };
    (count == 4 && class[..4].iter().copied().eq("Edit".encode_utf16())).then_some(())
}

fn edit_facts(edit: HWND) -> Option<EditFacts> {
    // SAFETY: GWL_STYLE reads style bits, never the control value.
    let style = unsafe { GetWindowLongPtrW(edit, GWL_STYLE) } as u32;
    let forbidden = (ES_PASSWORD | ES_READONLY | ES_NUMBER | ES_UPPERCASE | ES_LOWERCASE) as u32;
    if style == 0
        || style & (forbidden | WS_DISABLED) != 0
        || message(edit, EM_GETPASSWORDCHAR, 0, 0)? != 0
    {
        return None;
    }
    let length = message(edit, WM_GETTEXTLENGTH, 0, 0)?;
    let capacity = message(edit, EM_GETLIMITTEXT, 0, 0)?;
    let (start, end) = selection(edit)?;
    // An existing selection is user data: write-back never replaces it.
    (start == end && end <= length && length <= capacity).then_some(EditFacts {
        caret: start,
        length,
        capacity,
        multiline: style & ES_MULTILINE as u32 != 0,
    })
}

fn selection(edit: HWND) -> Option<(usize, usize)> {
    let mut start = u32::MAX;
    let mut end = u32::MAX;
    message(
        edit,
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    )?;
    (start != u32::MAX && end != u32::MAX).then_some((start as usize, end as usize))
}

fn replacement(text: &str, field: EditFacts) -> Option<Vec<u16>> {
    if text.is_empty() || text.contains('\0') || (!field.multiline && text.contains(['\n', '\r'])) {
        return None;
    }
    // Native multiline Edit requests use CRLF, while the Store's rope
    // contains logical LF. Refuse before dispatch if the full insert cannot fit.
    let mut payload: Vec<_> = text.replace('\n', "\r\n").encode_utf16().collect();
    if payload.len() > field.capacity.checked_sub(field.length)? {
        return None;
    }
    payload.push(0);
    Some(payload)
}

fn message(edit: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<usize> {
    let mut answer = 0;
    // SAFETY: Callers supply the argument forms for supported system-range
    // messages and keep any referenced buffers valid during the call.
    let sent = unsafe {
        SendMessageTimeoutW(
            edit,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            TIMEOUT_MS,
            &mut answer,
        )
    };
    (sent != 0).then_some(answer)
}

fn pin_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: OpenProcess returns an owned handle, or NULL on refusal.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn process_alive(process: &OwnedHandle) -> bool {
    // SAFETY: The owned process handle is live for the call. Zero wait is a probe.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn process_name(process: &OwnedHandle) -> Option<String> {
    let mut buffer = [0u16; 32768];
    let mut length = buffer.len() as u32;
    // SAFETY: The handle and writable, bounded UTF-16 buffer are held
    // until the call returns. No window contents or title are requested.
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut length)
    } == 0
    {
        return None;
    }
    let path = String::from_utf16(&buffer[..length as usize]).ok()?;
    let name = std::path::Path::new(&path)
        .file_stem()?
        .to_str()?
        .to_owned();
    (!name.is_empty()).then_some(name)
}

fn integrity_of(process: &OwnedHandle) -> Option<u32> {
    integrity(process.as_raw_handle())
}

fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = null_mut();
    // SAFETY: OpenProcessToken writes an owned token handle on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: This handle came from the successful OpenProcessToken call.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut required = 0;
    // SAFETY: A null buffer and zero size query the required length.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            null_mut(),
            0,
            &mut required,
        );
    }
    if required < size_of::<TOKEN_MANDATORY_LABEL>() as u32 || required > 4096 {
        return None;
    }
    let mut storage =
        vec![MaybeUninit::<usize>::uninit(); (required as usize).div_ceil(size_of::<usize>())];
    let mut actual = 0;
    // SAFETY: storage has suitable alignment and at least required writable
    // bytes. The API returns a valid label and SID pointer in the buffer.
    unsafe {
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            storage.as_mut_ptr().cast(),
            required,
            &mut actual,
        ) == 0
            || actual < size_of::<TOKEN_MANDATORY_LABEL>() as u32
        {
            return None;
        }
        let sid = (*storage.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
            .Label
            .Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return None;
        }
        let count = *GetSidSubAuthorityCount(sid);
        (count != 0).then(|| *GetSidSubAuthority(sid, u32::from(count - 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writeback_waits_through_the_target_windows_focus_handoff() {
        let window = 1usize as HWND;
        let edit = 2usize as HWND;
        let other_child = 3usize as HWND;
        let mut focus = GUITHREADINFO {
            hwndActive: window,
            ..Default::default()
        };
        assert_eq!(
            classify_edit_focus(window, edit, &focus, true),
            TargetFocus::Waiting
        );
        focus.hwndFocus = window;
        assert_eq!(
            classify_edit_focus(window, edit, &focus, true),
            TargetFocus::Waiting
        );
        assert_eq!(
            classify_edit_focus(window, edit, &focus, false),
            TargetFocus::Changed
        );
        focus.hwndFocus = edit;
        assert_eq!(
            classify_edit_focus(window, edit, &focus, true),
            TargetFocus::Waiting
        );
        focus.hwndCaret = edit;
        for returning in [true, false] {
            assert_eq!(
                classify_edit_focus(window, edit, &focus, returning),
                TargetFocus::Ready
            );
            focus.hwndFocus = other_child;
            assert_eq!(
                classify_edit_focus(window, edit, &focus, returning),
                TargetFocus::Changed
            );
            focus.hwndFocus = edit;
        }
        focus.hwndFocus = window;
        focus.hwndCaret = null_mut();
        focus.flags = GUI_INMENUMODE;
        assert_eq!(
            classify_edit_focus(window, edit, &focus, true),
            TargetFocus::Changed
        );
    }

    #[test]
    fn writeback_refuses_to_truncate_or_change_the_target_selection() {
        let field = EditFacts {
            caret: 1,
            length: 3,
            capacity: 6,
            multiline: true,
        };
        assert!(replacement("甲\n乙", field).is_none());
        assert_eq!(
            replacement("甲\n", field).map(|units| units[0..units.len() - 1].to_vec()),
            Some("甲\r\n".encode_utf16().collect()),
        );
        assert!(replacement("甲\0乙", field).is_none());
        assert!(
            replacement(
                "甲\n",
                EditFacts {
                    multiline: false,
                    ..field
                }
            )
            .is_none()
        );
        assert!(
            replacement(
                "😀",
                EditFacts {
                    capacity: 4,
                    ..field
                }
            )
            .is_none()
        );
    }
}
