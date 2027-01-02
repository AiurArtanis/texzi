//! The user's wall clock, for text inserted into a document.
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

fn now() -> SYSTEMTIME {
    let mut time = SYSTEMTIME::default();
    // SAFETY: the clock writes a single SYSTEMTIME to our stack.
    unsafe { GetLocalTime(&mut time) };
    time
}

pub(crate) fn today() -> [u16; 3] {
    let time = now();
    [time.wYear, time.wMonth, time.wDay]
}

pub(crate) fn date() -> String {
    let [year, month, day] = today();
    format!("{year:04}-{month:02}-{day:02}")
}

pub(crate) fn date_and_time() -> String {
    let time = now();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute
    )
}
