use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
};

use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION,
        STARTUPINFOW, WaitForSingleObject,
    },
};

pub(super) struct GuiProcess {
    pub id: u32,
    process: OwnedHandle,
}

impl GuiProcess {
    pub fn spawn(binary: &Path, args: &[OsString]) -> io::Result<Self> {
        let image: Vec<u16> = binary.as_os_str().encode_wide().chain([0]).collect();
        let mut command = command_line(binary, args)?;
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut child = PROCESS_INFORMATION::default();
        // Windows can pass unrelated inheritable handles even with all three stdio
        // streams redirected. The GUI needs none of the CLI caller's handles.
        // SAFETY: image and command are NUL-terminated and live throughout the call.
        // Windows may modify command. All other pointers are valid outputs or optional.
        let created = unsafe {
            CreateProcessW(
                image.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_NO_WINDOW,
                ptr::null(),
                ptr::null(),
                &startup,
                &mut child,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful CreateProcessW transfers both handles to the caller.
        let (process, thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(child.hProcess),
                OwnedHandle::from_raw_handle(child.hThread),
            )
        };
        drop(thread);
        Ok(Self {
            id: child.dwProcessId,
            process,
        })
    }

    pub fn wait(&self) -> io::Result<u32> {
        let handle = self.process.as_raw_handle();
        let mut code = 0;
        // SAFETY: self owns a process handle with wait and query rights.
        if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0
            || unsafe { GetExitCodeProcess(handle, &mut code) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }
}

fn command_line(binary: &Path, args: &[OsString]) -> io::Result<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for arg in std::iter::once(binary.as_os_str()).chain(args.iter().map(OsString::as_os_str)) {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(QUOTE);
        let mut slashes = 0;
        for unit in arg.encode_wide() {
            match unit {
                0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "参数包含空字符",
                    ));
                }
                SLASH => slashes += 1,
                other => {
                    // A quoted argument doubles backslashes only immediately before
                    // a quote, including the delimiter that closes the argument.
                    if other == QUOTE {
                        line.extend(std::iter::repeat_n(SLASH, slashes + 1));
                    }
                    line.extend(std::iter::repeat_n(SLASH, slashes));
                    slashes = 0;
                    line.push(other);
                }
            }
        }
        line.extend(std::iter::repeat_n(SLASH, slashes * 2));
        line.push(QUOTE);
    }
    line.push(0);
    if line.len() > 32_767 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "启动参数过长"));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn native_arguments_preserve_spaces_backslashes_and_non_unicode_units() {
        let program = Path::new(r"D:\中文 空格\texzi-app.exe");
        let odd_unit = OsString::from_wide(&[0xd800]);
        let args = [
            OsString::from(r#"r\"s"#),
            r"D:\".into(),
            "".into(),
            odd_unit,
        ];
        let actual = command_line(program, &args).unwrap();
        let mut expected: Vec<u16> = r#""D:\中文 空格\texzi-app.exe" "r\\\"s" "D:\\" "" ""#
            .encode_utf16()
            .collect();
        expected.extend([0xd800, b'"' as u16, 0]);
        assert_eq!(actual, expected);
        assert!(command_line(program, &["a\0b".into()]).is_err());
    }
}
