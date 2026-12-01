use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use texzi_document::{Eol, files::Encoding};

use crate::workspace::{GotoRequest, parse_goto};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Text,
    Json,
    Ndjson,
}

pub(super) struct Invocation {
    pub command: Command,
    pub format: Format,
}

pub(super) enum Command {
    Help,
    Version,
    Open(OpenArgs),
    Search(SearchArgs),
    Files(FilesArgs),
    Inspect(DocumentArgs),
    Eol(EolArgs),
    Context(MenuAction),
}

pub(super) struct OpenArgs {
    pub workspace: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub goto: Option<GotoRequest>,
    pub new_window: bool,
    pub wait: bool,
}

pub(super) struct SearchArgs {
    pub pattern: String,
    pub path: PathBuf,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub encoding: Option<Encoding>,
    pub max_entries: usize,
    pub max_hits: usize,
}

pub(super) struct FilesArgs {
    pub path: PathBuf,
    pub max_entries: usize,
    pub max_files: usize,
}

pub(super) struct DocumentArgs {
    pub files: Vec<PathBuf>,
    pub encoding: Option<Encoding>,
}

pub(super) struct EolArgs {
    pub documents: DocumentArgs,
    pub ending: Eol,
    pub mode: EolMode,
}

pub(super) enum EolMode {
    Check,
    InPlace,
    Output { path: PathBuf, force: bool },
    Stdout,
}

#[derive(Clone, Copy)]
pub(super) enum MenuAction {
    Status,
    Install,
    Uninstall,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Flag {
    Help,
    Json,
    Format,
    Workspace,
    Goto,
    NewWindow,
    Wait,
    Regex,
    CaseSensitive,
    WholeWord,
    Encoding,
    MaxEntries,
    MaxFiles,
    MaxHits,
    Check,
    InPlace,
    Output,
    Force,
    Stdout,
}

impl Flag {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "--help" | "-h" => Self::Help,
            "--json" => Self::Json,
            "--format" => Self::Format,
            "--workspace" => Self::Workspace,
            "--goto" | "-g" => Self::Goto,
            "--new-window" | "-n" => Self::NewWindow,
            "--wait" => Self::Wait,
            "--regex" | "-E" => Self::Regex,
            "--case-sensitive" | "-s" => Self::CaseSensitive,
            "--whole-word" | "-w" => Self::WholeWord,
            "--encoding" => Self::Encoding,
            "--max-entries" => Self::MaxEntries,
            "--max-files" => Self::MaxFiles,
            "--max-hits" => Self::MaxHits,
            "--check" => Self::Check,
            "--in-place" | "-i" => Self::InPlace,
            "--output" | "-o" => Self::Output,
            "--force" => Self::Force,
            "--stdout" => Self::Stdout,
            _ => return None,
        })
    }

    fn needs_value(self) -> bool {
        matches!(
            self,
            Self::Format
                | Self::Workspace
                | Self::Goto
                | Self::Encoding
                | Self::MaxEntries
                | Self::MaxFiles
                | Self::MaxHits
                | Self::Output
        )
    }
}

struct Options {
    flags: HashMap<Flag, Option<OsString>>,
    operands: Vec<OsString>,
}

impl Options {
    fn parse(args: impl Iterator<Item = OsString>, allowed: &[Flag]) -> Result<Self, String> {
        let mut flags = HashMap::new();
        let mut operands = Vec::new();
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            if arg == "--" {
                operands.extend(args);
                break;
            }
            let Some(name) = arg.to_str().filter(|s| s.starts_with('-') && *s != "-") else {
                operands.push(arg);
                continue;
            };
            let (name, attached) = name
                .split_once('=')
                .map_or((name, None), |(k, v)| (k, Some(v)));
            let flag = Flag::parse(name)
                .filter(|f| {
                    allowed.contains(f) || matches!(f, Flag::Help | Flag::Json | Flag::Format)
                })
                .ok_or_else(|| format!("不支持的选项 {name}"))?;
            let value = if flag.needs_value() {
                let value = match attached {
                    Some(text) => OsString::from(text),
                    None => args
                        .next_if(|v| {
                            v.to_str()
                                .is_none_or(|s| !s.starts_with("--") && Flag::parse(s).is_none())
                        })
                        .ok_or_else(|| format!("{name} 缺少参数"))?,
                };
                if value.is_empty() {
                    return Err(format!("{name} 缺少参数"));
                }
                Some(value)
            } else {
                if attached.is_some() {
                    return Err(format!("{name} 不接受参数"));
                }
                None
            };
            if flags.insert(flag, value).is_some() {
                return Err(format!("选项重复 {name}"));
            }
        }
        Ok(Self { flags, operands })
    }

    fn has(&self, flag: Flag) -> bool {
        self.flags.contains_key(&flag)
    }

    fn value(&self, flag: Flag) -> Option<&OsStr> {
        self.flags.get(&flag)?.as_deref()
    }

    fn format(&self, lists: bool) -> Result<Format, String> {
        let explicit = self.value(Flag::Format);
        if self.has(Flag::Json) && explicit.is_some() {
            return Err("--json 与 --format 只能指定一个".into());
        }
        if self.has(Flag::Json) {
            return Ok(Format::Json);
        }
        match explicit.map(OsStr::to_str) {
            None | Some(Some("text")) => Ok(Format::Text),
            Some(Some("json")) => Ok(Format::Json),
            Some(Some("ndjson")) if lists => Ok(Format::Ndjson),
            _ => Err("此命令不支持该输出格式".into()),
        }
    }

    fn budget(&self, flag: Flag, name: &str, default: usize) -> Result<usize, String> {
        match self.value(flag) {
            None => Ok(default),
            Some(v) => v
                .to_str()
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or_else(|| format!("{name} 必须是非负整数")),
        }
    }

    fn encoding(&self) -> Result<Option<Encoding>, String> {
        let Some(v) = self.value(Flag::Encoding) else {
            return Ok(None);
        };
        let enc = match v.to_str().unwrap_or("").to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Encoding::Utf8,
            "utf-16le" | "utf16le" => Encoding::Utf16Le,
            "utf-16be" | "utf16be" => Encoding::Utf16Be,
            "gbk" => Encoding::GbkWebEncodingRs0844,
            "gb18030" => Encoding::Gb18030WebEncodingRs0844,
            "windows-1252" | "cp1252" => Encoding::Windows1252,
            _ => return Err(format!("不支持的编码 {}", v.to_string_lossy())),
        };
        Ok(Some(enc))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Open,
    Search,
    Files,
    Inspect,
    Eol,
    Menu,
}

impl Kind {
    fn flags(self) -> &'static [Flag] {
        use Flag::*;
        match self {
            Self::Open => &[Workspace, Goto, NewWindow, Wait],
            Self::Search => &[
                Regex,
                CaseSensitive,
                WholeWord,
                Encoding,
                MaxEntries,
                MaxHits,
            ],
            Self::Files => &[MaxEntries, MaxFiles],
            Self::Inspect => &[Encoding],
            Self::Eol => &[Encoding, Check, InPlace, Output, Force, Stdout],
            Self::Menu => &[],
        }
    }
}

fn simple(command: Command) -> Invocation {
    Invocation {
        command,
        format: Format::Text,
    }
}

pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, String> {
    let mut args = args.into_iter().peekable();
    let Some(first) = args.peek() else {
        return Ok(simple(Command::Help));
    };
    let kind = match first.to_str() {
        Some("--version" | "-V" | "--help" | "-h" | "help") => {
            let version = first == "--version" || first == "-V";
            args.next();
            if args.next().is_some() {
                return Err("此选项不接受其他参数".into());
            }
            return Ok(simple(if version {
                Command::Version
            } else {
                Command::Help
            }));
        }
        Some("open") => Some(Kind::Open),
        Some("search") => Some(Kind::Search),
        Some("files") => Some(Kind::Files),
        Some("inspect") => Some(Kind::Inspect),
        Some("eol") => Some(Kind::Eol),
        Some("context-menu") => Some(Kind::Menu),
        _ => None,
    };
    if kind.is_some() {
        args.next();
    } else if let Some(name) = first.to_str()
        && !name.starts_with('-')
        && !name.contains(['/', '\\', ':', '.'])
        && matches!(Path::new(first).try_exists(), Ok(false))
    {
        return Err(format!(
            "未知命令 {name}。请用 texzi open <路径> 打开文件。"
        ));
    }
    let kind = kind.unwrap_or(Kind::Open);
    let opts = Options::parse(args, kind.flags())?;
    if opts.has(Flag::Help) {
        return Ok(simple(Command::Help));
    }
    let format = opts.format(matches!(kind, Kind::Search | Kind::Files))?;
    let command = command(kind, opts)?;
    Ok(Invocation { command, format })
}

fn command(kind: Kind, opts: Options) -> Result<Command, String> {
    let operands = &opts.operands;
    let path_or_dot = |idx: usize| {
        operands
            .get(idx)
            .map_or_else(|| PathBuf::from("."), PathBuf::from)
    };
    match kind {
        Kind::Open => {
            let goto = opts
                .value(Flag::Goto)
                .map(parse_goto)
                .transpose()
                .map_err(|e| e.to_string())?;
            let workspace = opts.value(Flag::Workspace).map(PathBuf::from);
            let new_window = opts.has(Flag::NewWindow);
            if operands.is_empty() && workspace.is_none() && goto.is_none() && !new_window {
                return Err("open 需要文件、文件夹、--goto 或 --new-window".into());
            }
            Ok(Command::Open(OpenArgs {
                workspace,
                goto,
                files: operands.iter().map(PathBuf::from).collect(),
                new_window,
                wait: opts.has(Flag::Wait),
            }))
        }
        Kind::Search => {
            if !(1..=2).contains(&operands.len()) {
                return Err("search 需要查询内容和可选的一个路径".into());
            }
            let pattern = operands[0]
                .to_str()
                .filter(|s| !s.is_empty())
                .ok_or("查询必须为非空 Unicode 文本")?
                .to_owned();
            Ok(Command::Search(SearchArgs {
                pattern,
                path: path_or_dot(1),
                regex: opts.has(Flag::Regex),
                case_sensitive: opts.has(Flag::CaseSensitive),
                whole_word: opts.has(Flag::WholeWord),
                encoding: opts.encoding()?,
                max_entries: opts.budget(Flag::MaxEntries, "--max-entries", 2000)?,
                max_hits: opts.budget(Flag::MaxHits, "--max-hits", 200)?,
            }))
        }
        Kind::Files => {
            if operands.len() > 1 {
                return Err("files 只接受一个根目录".into());
            }
            Ok(Command::Files(FilesArgs {
                path: path_or_dot(0),
                max_entries: opts.budget(Flag::MaxEntries, "--max-entries", 2000)?,
                max_files: opts.budget(Flag::MaxFiles, "--max-files", 2000)?,
            }))
        }
        Kind::Inspect => Ok(Command::Inspect(documents(&opts, operands)?)),
        Kind::Eol => eol(&opts),
        Kind::Menu => {
            if operands.len() != 1 {
                return Err("context-menu 需要 status、install 或 uninstall".into());
            }
            let action = match operands[0].to_str() {
                Some("status") => MenuAction::Status,
                Some("install") => MenuAction::Install,
                Some("uninstall") => MenuAction::Uninstall,
                _ => return Err("未知的 context-menu 操作".into()),
            };
            Ok(Command::Context(action))
        }
    }
}

fn documents(opts: &Options, files: &[OsString]) -> Result<DocumentArgs, String> {
    if files.is_empty() {
        return Err("请指定至少一个文件".into());
    }
    Ok(DocumentArgs {
        files: files.iter().map(PathBuf::from).collect(),
        encoding: opts.encoding()?,
    })
}

fn eol(opts: &Options) -> Result<Command, String> {
    let Some((ending, files)) = opts.operands.split_first() else {
        return Err("eol 需要 lf 或 crlf 和文件".into());
    };
    let ending = match ending.to_str() {
        Some("lf") => Eol::Lf,
        Some("crlf") => Eol::CrLf,
        _ => return Err("行尾只能选择 lf 或 crlf".into()),
    };
    let documents = documents(opts, files)?;
    if [Flag::Check, Flag::InPlace, Flag::Output, Flag::Stdout]
        .into_iter()
        .filter(|flag| opts.has(*flag))
        .count()
        != 1
    {
        return Err("请选择且只选择一种模式：--check、--in-place、--output 或 --stdout".into());
    }
    let force = opts.has(Flag::Force);
    if force && !opts.has(Flag::Output) {
        return Err("--force 只能与 --output 配合使用".into());
    }
    let mode = if let Some(path) = opts.value(Flag::Output) {
        if files.len() != 1 {
            return Err("--output 只接受一个输入文件".into());
        }
        EolMode::Output {
            path: PathBuf::from(path),
            force,
        }
    } else if opts.has(Flag::Stdout) {
        if files.len() != 1 || opts.has(Flag::Json) || opts.has(Flag::Format) {
            return Err("--stdout 仅接受一个文件，且不能同时指定输出格式".into());
        }
        EolMode::Stdout
    } else if opts.has(Flag::InPlace) {
        EolMode::InPlace
    } else {
        EolMode::Check
    };
    Ok(Command::Eol(EolArgs {
        documents,
        ending,
        mode,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(input: &[&str]) -> Result<Invocation, String> {
        parse(input.iter().map(OsString::from))
    }

    #[test]
    fn separator_keeps_pattern_and_path_operands_literal() {
        let parsed = args(&["search", "--format", "ndjson", "--", "-q", "--file"]).unwrap();
        assert_eq!(parsed.format, Format::Ndjson);
        let Command::Search(query) = parsed.command else {
            panic!("search")
        };
        assert_eq!(query.pattern, "-q");
        assert_eq!(query.path, Path::new("--file"));
        let parsed = args(&["open", "--json", "--", "--texzi-restore-window=v"]).unwrap();
        let Command::Open(open) = parsed.command else {
            panic!("open")
        };
        assert_eq!(open.files, [PathBuf::from("--texzi-restore-window=v")]);
    }

    #[test]
    fn rejects_incompatible_write_modes_before_dispatch() {
        for invocation in [
            vec!["eol", "lf", "a", "--stdout", "--format", "text"],
            vec!["eol", "lf", "a", "--stdout", "--json"],
            vec!["eol", "lf", "a", "b", "-o", "copy"],
            vec!["eol", "crlf", "a", "--force", "-i"],
            vec!["eol", "lf", "a", "-i", "--check"],
            vec!["search", "", "--json"],
            vec!["search", "x", "--max-entries", "-1"],
            vec!["open", "--workspace", "--not-an-option"],
            vec!["context-menu", "repair"],
        ] {
            assert!(args(&invocation).is_err(), "{invocation:?}");
        }
    }
}
