//! A Jump List belongs to the current installation (or portable location).
//! Never replay workbench recovery or history into Windows. Only user opens
//! after opt-in contribute, through the Shell's own recent-destination list.
use super::{Shell, update_release::Distribution};
use crate::workspace::{self, StartupMode};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{OnceLock, mpsc},
};

mod native;
const INSTALLED: &str = super::update_native::ID;
const PREFIX: &str = "--texzi-jump=";
const BLITZ: &str = "--texzi-taskbar-blitz";
static INSTANCE: OnceLock<Option<Instance>> = OnceLock::new();
static QUEUE: OnceLock<mpsc::Sender<Event>> = OnceLock::new();

struct Instance {
    id: String,
    exe: String,
}

fn instance() -> Option<&'static Instance> {
    INSTANCE
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            if exe.file_name()?.to_str()? != "texzi-app.exe" {
                return None;
            }
            let exe = local(&exe.canonicalize().ok()?)?;
            if !native::local_drive(&exe) {
                return None;
            }
            let id = match Distribution::running() {
                Distribution::Installed => return None, // OS package identity wins.
                Distribution::Native => INSTALLED.to_owned(),
                Distribution::Portable => {
                    format!("dev.texzi.portable.{:x}", Sha256::digest(exe.as_bytes()))
                }
            };
            Some(Instance { id, exe })
        })
        .as_ref()
}

pub(crate) fn app_id() -> String {
    instance().map_or_else(|| "dev.texzi.tx00".into(), |i| i.id.clone())
}

fn local(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    let path = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let b = path.as_bytes();
    if b.len() < 3
        || !b[0].is_ascii_alphabetic()
        || &b[1..3] != b":\\"
        || path[3..].contains([':', '/', '"', '%'])
        || path.chars().any(char::is_control)
        || path.encode_utf16().count() >= 260
        || path[3..].contains(r"\\")
        || path[3..].split('\\').any(|c| c.ends_with([' ', '.']))
    {
        return None;
    }
    Some(path.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    path: String,
    folder: bool,
}
impl Item {
    fn args(&self) -> String {
        if self.folder {
            format!(r#"--workspace "{}\.""#, self.path.trim_end_matches('\\'))
        } else {
            format!(r#"-- "{}""#, self.path)
        }
    }
    fn parse(args: &str) -> Option<Self> {
        let (raw, folder) = if let Some(value) = args
            .strip_prefix(r#"--workspace ""#)
            .and_then(|s| s.strip_suffix(r#"\.""#))
        {
            (
                if value.len() == 2 {
                    format!("{value}\\")
                } else {
                    value.to_owned()
                },
                true,
            )
        } else {
            (
                args.strip_prefix(r#"-- ""#)?.strip_suffix('"')?.to_owned(),
                false,
            )
        };
        let item = Self {
            path: local(Path::new(&raw))?,
            folder,
        };
        (item.args() == args).then_some(item)
    }
    fn exists(&self) -> bool {
        let path = Path::new(&self.path);
        native::local_drive(&self.path)
            && path
                .metadata()
                .is_ok_and(|m| if self.folder { m.is_dir() } else { m.is_file() })
            && path.canonicalize().ok().and_then(|p| local(&p)).as_ref() == Some(&self.path)
    }
}

pub(crate) fn startup(args: &[OsString]) -> Option<Result<StartupMode, ()>> {
    parse(args, || instance().map(|i| i.id.as_str()))
}

fn parse<'a>(
    args: &[OsString],
    identity: impl FnOnce() -> Option<&'a str>,
) -> Option<Result<StartupMode, ()>> {
    let id = args.first()?.to_str()?.strip_prefix(PREFIX)?;
    Some(if identity() == Some(id) {
        route(&args[1..])
    } else {
        Err(())
    })
}

fn route(args: &[OsString]) -> Result<StartupMode, ()> {
    match args {
        [task] if task == BLITZ => Ok(StartupMode::TaskbarBlitz),
        [task] if task == workspace::NEW_WINDOW => {
            workspace::parse_gui_args(args.to_vec()).map_err(|_| ())
        }
        [flag, path] if flag == "--workspace" || flag == "--" => {
            let args = format!(
                r#"{} "{}""#,
                flag.to_str().ok_or(())?,
                path.to_str().ok_or(())?
            );
            let item = Item::parse(&args).filter(Item::exists).ok_or(())?;
            workspace::parse_gui_args([flag.clone(), item.path.into()]).map_err(|_| ())
        }
        _ => Err(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Options {
    history: bool,
    labels: [&'static str; 4],
}
enum Event {
    Configure(Options, Option<crate::settings::TaskbarReset>),
    Open(PathBuf, bool),
}
pub(super) fn opened(path: &Path, folder: bool) {
    if let Some(tx) = QUEUE.get() {
        let _ = tx.send(Event::Open(path.to_owned(), folder));
    }
}

pub(super) fn watch(shell: &Rc<Shell>) {
    use nsh_core::prelude::effect;
    let Some(instance) = instance() else { return };
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("texzi-jump-list".into())
            .spawn(move || native::run(instance, rx));
        tx
    });
    let settings = shell.settings.clone();
    let configure = move || {
        let history = settings.effective(crate::settings::TASKBAR_HISTORY, None).0 == true;
        let labels =
            ["jump.window", "jump.blitz", "jump.files", "jump.folders"].map(crate::i18n::text);
        let _ = tx.send(Event::Configure(
            Options { history, labels },
            settings.taskbar_reset(&instance.id),
        ));
    };
    // Explicit startup requests can open files before the first effect.
    configure();
    effect(configure);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taskbar_routes_cannot_combine_blitz_with_an_editor_target() {
        let args = [format!("{PREFIX}portable.a").into(), BLITZ.into()];
        assert_eq!(
            parse(&args, || Some("portable.a")),
            Some(Ok(StartupMode::TaskbarBlitz))
        );
        assert_eq!(parse(&args, || Some("portable.b")), Some(Err(())));
        assert_eq!(parse(&args, || None), Some(Err(())));
        assert_eq!(
            parse(&[workspace::NEW_WINDOW.into()], || panic!(
                "ordinary startup"
            )),
            None
        );
        assert!(route(&[BLITZ.into(), "note.md".into()]).is_err());
        assert!(
            matches!(route(&[workspace::NEW_WINDOW.into()]),Ok(StartupMode::Explicit(request)) if request.new_window && request.files.is_empty())
        );
        assert!(route(&["--goto".into(), "text:1".into()]).is_err());
    }
    #[test]
    fn existing_destination_dispatches_exactly_then_rejects_after_removal() {
        let temp = std::env::temp_dir().join(format!("texzi 跳转 {}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let file = temp.join("稿 & 2.md");
        std::fs::write(&file, b"untouched").unwrap();
        let item = local(&file.canonicalize().unwrap()).unwrap();
        let args = ["--".into(), item.clone().into()];
        assert!(
            matches!(route(&args),Ok(StartupMode::Explicit(request)) if request.files==vec![PathBuf::from(&item)] && request.workspace.is_none())
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"untouched");
        std::fs::remove_file(file).unwrap();
        assert!(route(&args).is_err());
        std::fs::remove_dir(temp).unwrap();
    }

    #[test]
    fn destinations_round_trip_without_trusting_other_shell_commands() {
        for (path, folder) in [
            (r"D:\中文 空格\稿件.md", false),
            (r"D:\", true),
            (r"D:\中文 空格", true),
        ] {
            let entry = Item {
                path: path.into(),
                folder,
            };
            assert_eq!(Item::parse(&entry.args()), Some(entry));
        }
        for args in [
            r#"-- "file.md""#,
            r#"-- "\\server\private""#,
            r#"-- "D:\x" --goto "evil:1""#,
            r#"-- "D:\..\x""#,
            r#"-- "D:\%TMP%\x""#,
        ] {
            assert_eq!(Item::parse(args), None);
        }
    }
}
