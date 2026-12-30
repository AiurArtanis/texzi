use std::{
    ffi::{OsStr, OsString},
    fmt, fs, io,
    path::{Path, PathBuf},
};

pub const NEW_WINDOW: &str = "--texzi-new-window";
pub const RESUME_WINDOW: &str = "--texzi-restore-window=";
pub const STARTUP_FAULT: &str = "--tx00-fail-window-create";
pub const TAB_TRANSFER: &str = "--texzi-tab-transfer=";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GotoRequest {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupLaunchRequest {
    pub workspace: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub goto: Option<GotoRequest>,
    pub new_window: bool,
}

impl StartupLaunchRequest {
    /// The GUI parses these same option names. Positional paths come after
    /// the separator so no native path spelling is interpreted as an option.
    pub fn gui_args(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        if self.new_window {
            args.push(NEW_WINDOW.into());
        }
        if let Some(root) = &self.workspace {
            args.extend([OsString::from("--workspace"), root.as_os_str().to_owned()]);
        }
        if let Some(target) = &self.goto {
            let mut where_to = target.path.as_os_str().to_owned();
            where_to.push(format!(":{}:{}", target.line, target.column));
            args.extend([OsString::from("--goto"), where_to]);
        }
        if !self.files.is_empty() {
            args.push("--".into());
            args.extend(self.files.iter().map(|path| path.as_os_str().to_owned()));
        }
        args
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecoveryChild {
    Draft(String),
    Recent(String),
}

impl RecoveryChild {
    pub fn id(&self) -> &str {
        match self {
            Self::Draft(id) | Self::Recent(id) => id,
        }
    }

    pub fn argument(&self) -> String {
        let kind = match self {
            Self::Draft(_) => "draft",
            Self::Recent(_) => "recent",
        };
        format!("{RESUME_WINDOW}{kind}:{}", self.id())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StartupMode {
    #[default]
    RestoreAll,
    RestoreWindow(String),
    Automatic(RecoveryChild),
    Explicit(StartupLaunchRequest),
    TabTransfer(String),
    TaskbarBlitz,
}

impl StartupMode {
    /// Leave the folder this process was started in. Explorer uses the folder
    /// of the opened file, and Windows blocks renames of a working directory
    /// and every folder above it until the process ends. Child processes
    /// inherit the new directory too.
    pub fn leave_launch_folder(&mut self, home: &Path) -> std::io::Result<()> {
        if let Self::Explicit(request) = self {
            for path in request
                .workspace
                .iter_mut()
                .chain(&mut request.files)
                .chain(request.goto.iter_mut().map(|goto| &mut goto.path))
                .filter(|path| !path.is_absolute())
            {
                *path = std::path::absolute(&*path)?;
            }
        }
        std::env::set_current_dir(home)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct LaunchError(String);

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LaunchError {}

pub fn parse_gui_args(
    args: impl IntoIterator<Item = OsString>,
) -> Result<StartupMode, LaunchError> {
    let mut request = StartupLaunchRequest::default();
    let mut resume = None;
    let mut positional = false;
    let mut args = args.into_iter();
    let first = args.next();
    if let Some(token) = first
        .as_ref()
        .and_then(|arg| arg.to_str())
        .and_then(|arg| arg.strip_prefix(TAB_TRANSFER))
    {
        if args.next().is_some()
            || token.len() != 64
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(LaunchError("无效的标签交接编号".into()));
        }
        return Ok(StartupMode::TabTransfer(token.to_owned()));
    }
    let mut args = first.into_iter().chain(args);
    while let Some(arg) = args.next() {
        if positional {
            request.files.push(arg.into());
        } else if arg == "--" {
            positional = true;
        } else if arg == "--workspace" {
            if request.workspace.is_some() {
                return Err(LaunchError("一个窗口只能打开一个工作区".into()));
            }
            let root = args
                .next()
                .filter(|value| {
                    !value.is_empty()
                        && !matches!(
                            value.to_str(),
                            Some("--" | "--workspace" | "--goto" | "-g" | NEW_WINDOW)
                        )
                        && !value
                            .as_encoded_bytes()
                            .starts_with(RESUME_WINDOW.as_bytes())
                })
                .ok_or_else(|| LaunchError("--workspace 需要一个文件夹路径".into()))?;
            request.workspace = Some(workspace_argument(&root));
        } else if arg == "--goto" || arg == "-g" {
            if request.goto.is_some() {
                return Err(LaunchError("--goto 只能指定一个定位目标".into()));
            }
            let value = args
                .next()
                .ok_or_else(|| LaunchError("--goto 需要文件:行[:列]".into()))?;
            request.goto = Some(parse_goto(&value)?);
        } else if arg == NEW_WINDOW {
            request.new_window = true;
        } else if let Some(id) = arg.to_str().and_then(|arg| arg.strip_prefix(RESUME_WINDOW)) {
            let (id, mode): (&str, fn(String) -> StartupMode) =
                if let Some(id) = id.strip_prefix("draft:") {
                    (id, |id| StartupMode::Automatic(RecoveryChild::Draft(id)))
                } else if let Some(id) = id.strip_prefix("recent:") {
                    (id, |id| StartupMode::Automatic(RecoveryChild::Recent(id)))
                } else {
                    (id, StartupMode::RestoreWindow)
                };
            if resume.is_some()
                || id.is_empty()
                || id.len() > 68
                || !id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-')
            {
                return Err(LaunchError("无效的恢复窗口编号".into()));
            }
            resume = Some(mode(id.to_owned()));
        } else if arg.as_encoded_bytes().starts_with(b"-") {
            return Err(LaunchError(format!(
                "不支持的启动选项：{}",
                arg.to_string_lossy()
            )));
        } else {
            request.files.push(arg.into());
        }
    }
    if request != StartupLaunchRequest::default() {
        // Explicit work always takes precedence over opening an older record.
        Ok(StartupMode::Explicit(request))
    } else if let Some(mode) = resume {
        Ok(mode)
    } else {
        Ok(StartupMode::RestoreAll)
    }
}

fn workspace_argument(arg: &OsStr) -> PathBuf {
    let bytes = arg.as_encoded_bytes();
    if matches!(bytes, [drive, b':', b'"'] if drive.is_ascii_alphabetic()) {
        // A legacy Explorer template "%V" could produce D:" for a drive root.
        // Limit this exception to the explicit workspace option.
        let mut drive = native_prefix(arg, 2).to_owned();
        drive.push(r"\");
        drive.into()
    } else if bytes.last() == Some(&b'"') {
        native_prefix(arg, bytes.len() - 1).into()
    } else {
        arg.into()
    }
}

pub fn parse_goto(value: &OsStr) -> Result<GotoRequest, LaunchError> {
    let invalid = || LaunchError("定位目标须为文件:行[:列]，行和列从 1 开始".into());
    let bytes = value.as_encoded_bytes();
    let last = bytes
        .iter()
        .rposition(|byte| *byte == b':')
        .ok_or_else(invalid)?;
    let number = |value: &[u8]| {
        if !value.iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        std::str::from_utf8(value)
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|number| *number > 0)
            .ok_or_else(invalid)
    };
    let last_number = number(&bytes[last + 1..])?;
    let previous = bytes[..last]
        .iter()
        .rposition(|byte| *byte == b':')
        .filter(|at| !is_drive_separator(bytes, *at));
    let (end, line, column) = match previous {
        Some(at) => (at, number(&bytes[at + 1..last])?, last_number),
        None => (last, last_number, 1),
    };
    if end == 0 {
        return Err(invalid());
    }
    Ok(GotoRequest {
        // A colon is an ASCII boundary even in a non-Unicode Windows path.
        path: native_prefix(value, end).into(),
        line,
        column,
    })
}

fn native_prefix(value: &OsStr, before_ascii: usize) -> &OsStr {
    let bytes = value.as_encoded_bytes();
    assert!(bytes[before_ascii].is_ascii());
    // The encoded bytes came from this OsStr, and the split is at an ASCII boundary.
    unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[..before_ascii]) }
}

fn is_drive_separator(bytes: &[u8], at: usize) -> bool {
    at == 1 && bytes[0].is_ascii_alphabetic()
        || at == 5 && bytes.starts_with(br"\\?\") && bytes[4].is_ascii_alphabetic()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceErrorKind {
    NotFound,
    BrokenLink,
    NotADirectory,
    PermissionDenied,
    Io,
}

#[derive(Debug)]
pub struct WorkspaceError {
    pub path: PathBuf,
    pub kind: WorkspaceErrorKind,
    source: Option<io::Error>,
}

impl WorkspaceError {
    fn io(path: &Path, source: io::Error, broken_link: bool) -> Self {
        let kind = match source.kind() {
            io::ErrorKind::NotFound if broken_link => WorkspaceErrorKind::BrokenLink,
            io::ErrorKind::NotFound => WorkspaceErrorKind::NotFound,
            io::ErrorKind::NotADirectory => WorkspaceErrorKind::NotADirectory,
            io::ErrorKind::PermissionDenied => WorkspaceErrorKind::PermissionDenied,
            _ => WorkspaceErrorKind::Io,
        };
        Self {
            path: path.into(),
            kind,
            source: Some(source),
        }
    }

    pub fn reason(&self) -> &'static str {
        match self.kind {
            WorkspaceErrorKind::NotFound => "找不到工作区文件夹",
            WorkspaceErrorKind::BrokenLink => "工作区文件夹的链接目标不可用",
            WorkspaceErrorKind::NotADirectory => "工作区路径不是文件夹",
            WorkspaceErrorKind::PermissionDenied => "无权访问此文件夹",
            WorkspaceErrorKind::Io => "无法读取工作区文件夹",
        }
    }
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}：{}", self.reason(), self.path.display())?;
        if let Some(source) = &self.source
            && self.kind == WorkspaceErrorKind::Io
        {
            write!(f, "（{source}）")?;
        }
        Ok(())
    }
}

impl std::error::Error for WorkspaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|error| error as _)
    }
}

pub fn resolve_workspace_root(path: &Path) -> Result<PathBuf, WorkspaceError> {
    // Components remove a trailing "/." from the Explorer template for
    // the leaf probe, so a broken selected junction is still identifiable.
    let leaf: PathBuf = path.components().collect();
    let entry =
        fs::symlink_metadata(&leaf).map_err(|error| WorkspaceError::io(path, error, false))?;
    let canonical = path
        .canonicalize()
        .map_err(|error| WorkspaceError::io(path, error, is_link(&entry)))?;
    let metadata = canonical
        .metadata()
        .map_err(|error| WorkspaceError::io(path, error, false))?;
    if !metadata.is_dir() {
        return Err(WorkspaceError {
            path: path.into(),
            kind: WorkspaceErrorKind::NotADirectory,
            source: None,
        });
    }
    fs::read_dir(&canonical).map_err(|error| WorkspaceError::io(path, error, false))?;
    Ok(canonical)
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Directory junctions are reparse points but are not symlinks to std.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<StartupMode, LaunchError> {
        parse_gui_args(args.iter().map(OsString::from))
    }

    // The working directory belongs to the whole process. This test runs itself
    // again as a child that starts inside the folder it has to release.
    #[cfg(windows)]
    #[test]
    fn a_launched_window_leaves_the_folder_it_was_started_in() {
        const BASE: &str = "TEXZI_TEST_LAUNCH_BASE";
        if let Some(base) = std::env::var_os(BASE) {
            let folder = std::env::current_dir().unwrap();
            let mut startup = parse(&["--goto", "正文.md:2", "--", "-附录.md"]).unwrap();
            let program = std::env::current_exe().unwrap();
            startup
                .leave_launch_folder(program.parent().unwrap())
                .unwrap();
            let StartupMode::Explicit(request) = startup else {
                panic!("explicit launch")
            };
            assert_eq!(request.goto.unwrap().path, folder.join("正文.md"));
            assert_eq!(request.files, [folder.join("-附录.md")]);
            let base = PathBuf::from(base);
            std::fs::rename(base.join("上级"), base.join("改名")).unwrap();
            return;
        }
        let base = std::env::temp_dir().join(format!("texzi-launch-{}", std::process::id()));
        let folder = base.join("上级").join("下级");
        std::fs::create_dir_all(&folder).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "workspace::tests::a_launched_window_leaves_the_folder_it_was_started_in",
            ])
            .env(BASE, &base)
            .current_dir(&folder)
            .output()
            .unwrap();
        let renamed = base.join("改名").join("下级").is_dir();
        std::fs::remove_dir_all(base).unwrap();
        assert!(child.status.success(), "{child:?}");
        assert!(renamed);
    }

    #[test]
    fn explicit_argv_round_trips_without_cropping_ordinary_paths() {
        let request = StartupLaunchRequest {
            workspace: Some(r"D:\中文 空格\.".into()),
            files: vec!["-notes.md".into(), "normal\"".into()],
            goto: Some(GotoRequest {
                path: r"\\?\D:\中文 空格\a.md".into(),
                line: 13,
                column: 8,
            }),
            new_window: true,
        };
        assert_eq!(
            parse_gui_args(request.gui_args()).unwrap(),
            StartupMode::Explicit(request)
        );
        assert_eq!(
            parse(&["--workspace", "D:\""]).unwrap(),
            StartupMode::Explicit(StartupLaunchRequest {
                workspace: Some(r"D:\".into()),
                ..Default::default()
            })
        );
        assert_eq!(
            parse(&["D:\""]).unwrap(),
            StartupMode::Explicit(StartupLaunchRequest {
                files: vec!["D:\"".into()],
                ..Default::default()
            })
        );
    }

    #[test]
    fn startup_routes_no_arguments_explicit_and_old_record_separately() {
        assert_eq!(parse(&[]).unwrap(), StartupMode::RestoreAll);
        for child in [
            RecoveryChild::Draft("12".into()),
            RecoveryChild::Recent("34".into()),
        ] {
            let arg = child.argument();
            assert_eq!(parse(&[&arg]).unwrap(), StartupMode::Automatic(child));
            assert!(matches!(
                parse(&[&arg, "file.md"]),
                Ok(StartupMode::Explicit(_))
            ));
        }
        assert!(parse(&["--texzi-restore-window=draft:../bad"]).is_err());
        assert_eq!(
            parse(&["--texzi-restore-window=123-456"]).unwrap(),
            StartupMode::RestoreWindow("123-456".into())
        );
        for args in [
            vec!["--workspace", r"D:\.\"],
            vec!["--goto", r"D:\notes.md:13"],
            vec!["notes.md"],
            vec![NEW_WINDOW],
            vec!["--texzi-restore-window=123-456", "notes.md"],
        ] {
            assert!(matches!(parse(&args).unwrap(), StartupMode::Explicit(_)));
        }
        assert!(parse(&["--texzi-restore-window=.."]).is_err());
        assert!(parse(&["--workspace", "A", "--workspace", "B"]).is_err());
        assert_eq!(
            parse(&["--workspace", "--goto", "notes.md:1:3"])
                .unwrap_err()
                .to_string(),
            "--workspace 需要一个文件夹路径"
        );
        assert!(parse(&["--workspace", r".\--goto", "--", "--workspace"]).is_ok());
    }

    #[test]
    fn tab_handoff_accepts_only_one_opaque_token() {
        let token = "ab73".repeat(16);
        let flag = format!("{TAB_TRANSFER}{token}");
        assert_eq!(parse(&[&flag]).unwrap(), StartupMode::TabTransfer(token));
        assert!(parse(&[&flag, "notes.md"]).is_err());
        assert!(parse(&[NEW_WINDOW, &flag]).is_err());
        assert!(parse(&["--texzi-tab-transfer=../draft.json"]).is_err());
        assert!(matches!(
            parse(&["--", &flag]).unwrap(),
            StartupMode::Explicit(_)
        ));
    }

    #[test]
    fn roots_are_absolute_readable_directories_and_report_type_mismatch() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("texzi workspace 中文 {nonce}"));
        fs::create_dir(&root).unwrap();
        let regular = root.join("notes.txt");
        fs::write(&regular, "正文").unwrap();
        assert_eq!(
            resolve_workspace_root(&root.join(".")).unwrap(),
            root.canonicalize().unwrap()
        );
        assert_eq!(
            resolve_workspace_root(&regular).unwrap_err().kind,
            WorkspaceErrorKind::NotADirectory
        );
        assert_eq!(
            resolve_workspace_root(&root.join("missing"))
                .unwrap_err()
                .kind,
            WorkspaceErrorKind::NotFound
        );
        fs::remove_file(regular).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn goto_parses_the_right_side_without_consuming_the_drive_separator() {
        for (value, expected, line, column) in [
            (r"D:\a\b.rs:13:8", r"D:\a\b.rs", 13, 8),
            (r"D:\中文 空格\b.rs:13", r"D:\中文 空格\b.rs", 13, 1),
            (r"\\?\D:\b.rs:13:8", r"\\?\D:\b.rs", 13, 8),
            (r"D:b.rs:13", r"D:b.rs", 13, 1),
            ("file.md:1:3", "file.md", 1, 3),
        ] {
            let target = parse_goto(OsStr::new(value)).unwrap();
            assert_eq!(target.path, Path::new(expected));
            assert_eq!((target.line, target.column), (line, column));
        }
        for value in [
            "D:",
            "file.md",
            ":4",
            "file.md:0",
            "file.md:1:0",
            "file.md:x:1",
        ] {
            assert!(parse_goto(OsStr::new(value)).is_err(), "{value}");
        }
    }
}
