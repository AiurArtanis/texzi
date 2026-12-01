use std::{
    fs, io,
    path::{Path, PathBuf},
};

mod windows;

use super::{args::OpenArgs, output::Report};
use crate::workspace::{StartupLaunchRequest, resolve_workspace_root};

fn readable_file(path: &Path) -> io::Result<PathBuf> {
    let canonical = fs::canonicalize(path)?;
    if !canonical.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "目标不是普通文件",
        ));
    }
    fs::File::open(&canonical)?;
    Ok(canonical)
}

fn validate(args: OpenArgs, report: &mut Report) -> StartupLaunchRequest {
    let mut request = StartupLaunchRequest {
        new_window: args.new_window,
        ..Default::default()
    };
    let mut root = args.workspace;
    for path in args.files {
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                if root.is_some() {
                    report.fail(
                        2,
                        "usage_error",
                        Some(&path),
                        "一个窗口只能打开一个工作区根目录",
                    );
                } else {
                    root = Some(path);
                }
            }
            Ok(_) => match readable_file(&path) {
                Ok(file) => request.files.push(file),
                Err(e) => report.fail(3, "io_error", Some(&path), e.to_string()),
            },
            Err(e) => report.fail(3, "io_error", Some(&path), e.to_string()),
        }
    }
    if let Some(root) = root {
        match resolve_workspace_root(&root) {
            Ok(path) => request.workspace = Some(path),
            Err(e) => report.fail(3, "io_error", Some(&root), e.to_string()),
        }
    }
    if let Some(mut target) = args.goto {
        match readable_file(&target.path) {
            Ok(path) => {
                target.path = path;
                request.goto = Some(target);
            }
            Err(e) => report.fail(3, "io_error", Some(&target.path), e.to_string()),
        }
    }
    request
}

pub(super) fn open(args: OpenArgs) -> Report {
    let mut report = Report::new("open");
    let wait = args.wait;
    let request = validate(args, &mut report);
    if report.code == 2 {
        return report;
    }
    let binary = match std::env::current_exe() {
        Ok(cli) => cli.with_file_name("texzi-app.exe"),
        Err(e) => {
            report.fail(4, "internal_error", None, e.to_string());
            return report;
        }
    };
    if report.code != 0 {
        // Preserve both independent diagnoses without starting a window on bad input.
        match binary.metadata() {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => report.fail(4, "gui_launch", Some(&binary), "同包工作台不是普通文件"),
            Err(e) => report.fail(4, "gui_launch", Some(&binary), e.to_string()),
        }
        return report;
    }
    match windows::GuiProcess::spawn(&binary, &request.gui_args()) {
        Ok(child) => {
            report.data.insert("pid".into(), child.id.into());
            if wait {
                match child.wait() {
                    Ok(0) => {}
                    Ok(status) => report.fail(
                        4,
                        "gui_exit",
                        Some(&binary),
                        format!("工作台退出状态 {status}"),
                    ),
                    Err(e) => report.fail(4, "gui_wait", Some(&binary), e.to_string()),
                }
            }
        }
        Err(e) => report.fail(4, "gui_launch", Some(&binary), e.to_string()),
    }
    report
}
