//! Console entry and machine-readable command results.
mod args;
mod document;
mod launch;
mod matcher;
mod output;
mod search;

use args::{Command, Invocation, MenuAction};
use output::Report;
use std::{
    ffi::OsString,
    io::{self, Write},
};

const PRODUCT_VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
Texzi — Windows 文本编辑器命令行
用法:
  texzi <文件... | 文件夹>
  texzi open [--workspace 目录] [文件...] [-n|--new-window] [--wait] [--json]
  texzi --goto 文件:行[:列]    或    texzi open -g 文件:行[:列]
  texzi search 查询 [路径] [-s|--case-sensitive] [-w|--whole-word] [-E|--regex]
               [--encoding 编码] [--max-entries N] [--max-hits N] [--format text|json|ndjson] [--json]
  texzi files [目录] [--max-entries N] [--max-files N] [--format text|json|ndjson] [--json]
  texzi inspect 文件... [--encoding 编码] [--json]
  texzi eol lf|crlf 文件... [--encoding 编码] (--check | -i|--in-place | -o|--output 目标 [--force] | --stdout) [--json]
  texzi context-menu status|install|uninstall [--json]
  texzi --help | --version

search 和 files 省略路径时使用当前目录。可用 -- 结束选项后传入以 - 开头的路径或查询。
目录搜索默认最多检查 2000 项、返回 200 处，分块读取 UTF-8、带 BOM 的 UTF-16 和可往返 GBK，文件 16 MiB、单行 1 MiB，coverageIncomplete 和 skippedContent 显示漏搜及原因。单文件可指定编码。
支持的编码: utf-8、utf-16le、utf-16be、gbk、gb18030、windows-1252。行列从 1 起算，列按字素。
inspect 与 eol 的完整模型上限为 256 MiB 和 200 万行。--stdout 只输出一个文件的转换后字节。
open 启动同目录 texzi-app.exe，--wait 等待该窗口退出。右键菜单由当前用户显式安装或移除。
在 GUI 中按 Ctrl+F 打开查找，可在面板内展开文内替换。Markdown 排版、分屏和 Zen 使用 GUI。
退出码: 0 成功，1 完整零命中或行尾不符，2 用法或正则语法错误，3 文件或编码错误，4 内部或子进程错误，5 预算截断。
";

pub fn run(args: impl IntoIterator<Item = OsString>) -> u8 {
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut errors = io::stderr().lock();
    match execute(args, &mut output, &mut errors).and_then(|code| {
        output.flush()?;
        Ok(code)
    }) {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(errors, "texzi: {error}");
            4
        }
    }
}

fn execute(
    args: impl IntoIterator<Item = OsString>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Invocation { command, format } = match args::parse(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            writeln!(err, "texzi: {message}")?;
            return Ok(2);
        }
    };
    let report = match command {
        Command::Help => {
            out.write_all(HELP.as_bytes())?;
            return Ok(0);
        }
        Command::Version => {
            writeln!(out, "texzi {PRODUCT_VERSION}")?;
            return Ok(0);
        }
        Command::Open(args) => launch::open(args),
        Command::Search(args) => search::search(&args),
        Command::Files(args) => search::files(&args),
        Command::Inspect(args) => document::inspect(&args),
        Command::Eol(args) => document::eol(&args),
        Command::Context(action) => menu(action),
    };
    let code = report.code;
    report.write(format, out, err)?;
    Ok(code)
}

fn menu(action: MenuAction) -> Report {
    use crate::explorer_menu::MenuState;

    let mut report = Report::new("context-menu");
    let status = match action {
        MenuAction::Status => crate::explorer_menu::status(),
        MenuAction::Install => crate::explorer_menu::install(),
        MenuAction::Uninstall => crate::explorer_menu::uninstall(),
    };
    let (status, failure) = match status {
        Ok(status) => {
            let failure = match action {
                MenuAction::Install if status.state != MenuState::Healthy => {
                    Some("右键入口未完整启用".to_owned())
                }
                MenuAction::Uninstall if status.state != MenuState::NotInstalled => {
                    Some("右键入口仍有未移除的内容".to_owned())
                }
                _ => None,
            };
            (Some(status), failure)
        }
        Err(error) => {
            let current = match action {
                MenuAction::Status => None,
                _ => crate::explorer_menu::status().ok(),
            };
            (current, Some(error.to_string()))
        }
    };
    if let Some(status) = status {
        match serde_json::to_value(status) {
            Ok(serde_json::Value::Object(fields)) => report.data = fields,
            _ => {
                report.fail(4, "internal_error", None, "无法序列化右键菜单状态");
                return report;
            }
        }
    }
    if let Some(error) = failure {
        report.fail(3, "registry_error", None, error);
    }
    report
}
