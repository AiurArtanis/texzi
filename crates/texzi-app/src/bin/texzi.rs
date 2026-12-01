use std::{env, ffi::OsStr, process::ExitCode};

fn main() -> ExitCode {
    if env::args_os().nth(1).as_deref() == Some(OsStr::new(texzi_search::pcre::WORKER_FLAG)) {
        return ExitCode::from(texzi_search::pcre::worker_main() as u8);
    }
    #[cfg(windows)]
    {
        ExitCode::from(texzi_app::cli::run(env::args_os().skip(1)))
    }
    #[cfg(not(windows))]
    {
        eprintln!("Texzi requires Windows.");
        ExitCode::from(4)
    }
}
