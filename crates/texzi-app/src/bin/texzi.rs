use std::{env, ffi::OsStr, process::ExitCode};

#[cfg(windows)]
#[path = "../update_deploy.rs"]
mod update_deploy;

fn main() -> ExitCode {
    #[cfg(windows)]
    if env::args_os().nth(1).as_deref() == Some(OsStr::new(update_deploy::HELPER_FLAG)) {
        return match update_deploy::run_helper() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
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
