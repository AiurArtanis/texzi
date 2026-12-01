use std::{
    io::{self, Write},
    path::Path,
};

use serde_json::{Map, Value, json};

use super::args::Format;

pub(super) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(super) struct Report {
    command: &'static str,
    pub data: Map<String, Value>,
    pub raw: Option<Vec<u8>>,
    pub code: u8,
    reason: String,
    errors: Vec<Value>,
}

// The documented exit codes are ordered by meaning, not by their number.
fn priority(code: u8) -> u8 {
    match code {
        2 => 5,
        4 => 4,
        3 => 3,
        5 => 2,
        1 => 1,
        _ => 0,
    }
}

impl Report {
    pub fn new(command: &'static str) -> Self {
        Self {
            command,
            code: 0,
            reason: "completed".into(),
            data: Map::new(),
            raw: None,
            errors: Vec::new(),
        }
    }

    fn outcome(&mut self, code: u8, reason: &str) {
        if priority(code) > priority(self.code) {
            self.code = code;
            self.reason = reason.into();
        }
    }

    pub fn negative(&mut self) {
        self.outcome(1, "completed");
    }

    pub fn truncate(&mut self, reason: &str) {
        self.outcome(5, reason);
    }

    pub fn fail(
        &mut self,
        code: u8,
        reason: &str,
        path: Option<&Path>,
        message: impl Into<String>,
    ) {
        self.outcome(code, reason);
        self.errors
            .push(json!({"reason":reason, "path":path.map(path_text), "message":message.into()}));
    }

    fn print_errors(&self, err: &mut impl Write) -> io::Result<()> {
        for issue in &self.errors {
            if let Some(path) = issue["path"].as_str() {
                write!(err, "{path}: ")?;
            }
            writeln!(err, "{}", issue["message"].as_str().unwrap_or_default())?;
        }
        Ok(())
    }

    pub fn write(
        mut self,
        format: Format,
        out: &mut impl Write,
        err: &mut impl Write,
    ) -> io::Result<()> {
        if self.code == 2 {
            return self.print_errors(err);
        }
        if let Some(bytes) = self.raw.take() {
            if self.code != 0 {
                return self.print_errors(err);
            }
            return out.write_all(&bytes);
        }
        if format == Format::Text {
            self.text(out)?;
            return self.print_errors(err);
        }
        if self.command == "open" && self.code == 3 {
            self.print_errors(err)?;
        }
        if format == Format::Ndjson {
            let (name, kind) = if self.command == "search" {
                ("hits", "hit")
            } else {
                ("files", "file")
            };
            if let Some(Value::Array(items)) = self.data.remove(name) {
                for mut row in items {
                    row["type"] = kind.into();
                    write_json(out, &row)?;
                }
            }
            self.data.insert("type".into(), "summary".into());
        }
        self.data.insert("schemaVersion".into(), 1.into());
        self.data.insert("command".into(), self.command.into());
        self.data.insert("exitCode".into(), self.code.into());
        self.data.insert("ok".into(), (self.code == 0).into());
        self.data.insert("complete".into(), (self.code <= 1).into());
        self.data.insert("stopReason".into(), self.reason.into());
        self.data.insert("errors".into(), Value::Array(self.errors));
        write_json(out, &self.data)
    }

    fn text(&self, out: &mut impl Write) -> io::Result<()> {
        let d = &self.data;
        match self.command {
            "search" => {
                if let Some(hits) = d.get("hits").and_then(Value::as_array) {
                    for h in hits {
                        writeln!(
                            out,
                            "{}:{}:{}: {}",
                            string(h, "path"),
                            h["line"],
                            h["column"],
                            string(h, "preview")
                        )?;
                    }
                }
                if self.code <= 1 {
                    let stats = d.get("stats").unwrap_or(&Value::Null);
                    let label = if self.code == 1 {
                        "未找到匹配"
                    } else {
                        "搜索完成"
                    };
                    writeln!(
                        out,
                        "{label}（已完成范围扫描：检查 {} 项，可读文本 {} 个，策略跳过 {} 项）",
                        stats["visitedEntries"],
                        stats["scannedTextFiles"],
                        stats["skippedByPolicy"]
                    )?;
                }
            }
            "files" | "inspect" | "eol" => {
                if let Some(items) = d.get("files").and_then(Value::as_array) {
                    for item in items {
                        match self.command {
                            "files" => writeln!(out, "{}", string(item, "path"))?,
                            "eol" => writeln!(
                                out,
                                "{}\t{}",
                                string(item, "path"),
                                string(item, "status")
                            )?,
                            _ => {
                                write!(
                                    out,
                                    "{}\t{}",
                                    string(item, "path"),
                                    string(item, "status")
                                )?;
                                for key in [
                                    "bytes",
                                    "encoding",
                                    "bom",
                                    "logicalLines",
                                    "eol",
                                    "eolCounts",
                                    "modeEligibility",
                                    "incompleteReason",
                                    "candidateEncodings",
                                ] {
                                    if let Some(v) = item.get(key) {
                                        write!(out, "\t{key}=")?;
                                        if let Some(text) = v.as_str() {
                                            write!(out, "{text}")?;
                                        } else {
                                            write!(out, "{v}")?;
                                        }
                                    }
                                }
                                writeln!(out)?;
                            }
                        }
                    }
                }
            }
            "open" => {
                if let Some(pid) = d.get("pid") {
                    writeln!(out, "已启动 texzi（PID {pid}）")?;
                }
            }
            "context-menu" => {
                if let Some(state) = d.get("state").and_then(Value::as_str) {
                    writeln!(
                        out,
                        "{state}\t{}",
                        d.get("expectedExe").and_then(Value::as_str).unwrap_or("")
                    )?;
                }
            }
            _ => {}
        }
        if self.code == 5 || d.get("truncated") == Some(&Value::Bool(true)) {
            let limits = d
                .get("truncationReasons")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                });
            writeln!(
                out,
                "仅扫描部分范围：已达上限（{}），尚有未检查项。",
                limits
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&self.reason)
            )?;
            if self.command == "files" {
                writeln!(out, "仅对已收集的文件子集排序。")?;
            }
        } else if self.code >= 3 && matches!(self.command, "search" | "files") {
            writeln!(
                out,
                "扫描未完成（{}），上方仅列出已取得的结果。",
                self.reason
            )?;
        }
        Ok(())
    }
}

fn string<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or_default()
}

fn write_json(out: &mut impl Write, value: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_outcomes_keep_diagnostics_and_respect_documented_order() {
        let mut report = Report::new("search");
        report.negative();
        report.truncate("max_hits");
        report.fail(3, "io_error", None, "missing");
        report.truncate("max_entries");
        report.fail(4, "worker_error", None, "stopped");
        assert_eq!(report.code, 4);
        let mut out = Vec::new();
        report
            .write(Format::Ndjson, &mut out, &mut Vec::new())
            .unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["type"], "summary");
        assert_eq!(v["errors"].as_array().unwrap().len(), 2);
        assert_eq!(v["complete"], false);
    }
}
