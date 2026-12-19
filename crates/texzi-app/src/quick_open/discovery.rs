//! Workspace-only discovery. Keep the public CLI walk's budgets separate.
use super::*;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRules {
    pub max_scan_files: usize,
    pub exclude_globs: Vec<String>,
}
impl Default for FolderRules {
    fn default() -> Self {
        Self {
            max_scan_files: ScanLimits::default().max_files,
            exclude_globs: Vec::new(),
        }
    }
}

impl FolderRules {
    pub fn compile(&self) -> Option<Policy> {
        if !(1..=100_000).contains(&self.max_scan_files) || self.exclude_globs.len() > 256 {
            return None;
        }
        let mut builder = GlobSetBuilder::new();
        for raw in
            self.exclude_globs
                .iter()
                .map(String::as_str)
                .chain([".git", "node_modules", "target"])
        {
            let pattern = raw.trim().replace('\\', "/");
            if pattern.is_empty()
                || pattern.len() > 512
                || pattern.starts_with('/')
                || pattern.split('/').any(|p| matches!(p, "." | ".." | ""))
            {
                return None;
            }
            let glob = if pattern.contains('/') {
                pattern
            } else {
                format!("**/{pattern}")
            };
            let mut add = |g: &str| {
                builder.add(
                    GlobBuilder::new(g)
                        .literal_separator(true)
                        .case_insensitive(true)
                        .build()
                        .ok()?,
                );
                Some(())
            };
            add(&glob)?;
            // Avoid even opening a pruned subtree (e.g. dist/**).
            if let Some(base) = glob.strip_suffix("/**") {
                add(base)?;
            }
        }
        Some(Policy {
            patterns: builder.build().ok()?,
            limits: ScanLimits {
                max_files: self.max_scan_files,
                max_entries: (self.max_scan_files * 8).clamp(16_384, 250_000),
                max_errors: 20,
            },
        })
    }
}

#[derive(Clone)]
pub struct Policy {
    pub limits: ScanLimits,
    patterns: GlobSet,
}
impl Policy {
    pub fn excludes(&self, relative: &Path) -> bool {
        self.patterns.is_match(relative)
    }
    pub fn pruned(&self, relative: &Path) -> bool {
        relative
            .ancestors()
            .take_while(|p| !p.as_os_str().is_empty())
            .any(|p| self.excludes(p))
    }
}

/// Entries read, errors retained and elapsed time are bounded independently of
/// the user's file budget. Sort each sibling set before consuming the budget.
pub fn discover(
    root: &Path,
    policy: &Policy,
    cancel: &AtomicBool,
    reason: &'static str,
) -> ScanReport {
    let start = Instant::now();
    let limits = policy.limits;
    let mut report = ScanReport::default();
    let mut pending = vec![root.to_owned()];
    let mut reads = 0;
    let expired = || start.elapsed() >= Duration::from_secs(15);
    'walk: while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Acquire) {
            report.cancelled = true;
            break;
        }
        if expired() {
            report.limited = true;
            break;
        }
        report.scanned += 1;
        let metadata = match fs::symlink_metadata(&path) {
            Err(reason) => {
                report.skipped += 1;
                error(&mut report, limits, &path, reason);
                continue;
            }
            Ok(meta) if linked(&meta) => {
                report.skipped += 1;
                continue;
            }
            Ok(meta) => meta,
        };
        if metadata.is_dir() {
            let entries = match fs::read_dir(&path) {
                Err(reason) => {
                    report.skipped += 1;
                    error(&mut report, limits, &path, reason);
                    continue;
                }
                Ok(entries) => entries,
            };
            let mut children = Vec::new();
            for entry in entries {
                if cancel.load(Ordering::Acquire) {
                    report.cancelled = true;
                    break 'walk;
                }
                if reads >= limits.max_entries || expired() {
                    report.limited = true;
                    break;
                }
                reads += 1;
                match entry {
                    Ok(child) => {
                        let child = child.path();
                        let Ok(relative) = child.strip_prefix(root) else {
                            report.skipped += 1;
                            continue;
                        };
                        if policy.excludes(relative) {
                            report.excluded += 1;
                            report.skipped += 1;
                        } else {
                            children.push(child);
                        }
                    }
                    Err(reason) => {
                        report.skipped += 1;
                        error(&mut report, limits, &path, reason);
                    }
                }
            }
            children.sort();
            pending.extend(children.into_iter().rev());
        } else if metadata.is_file() {
            if report.files.len() == limits.max_files {
                report.limited = true;
                break;
            }
            let relative = path
                .strip_prefix(root)
                .expect("only descendants were queued");
            report.files.push(Candidate {
                display: relative_display(relative),
                path,
            });
        } else {
            report.skipped += 1;
        }
    }
    report.cancelled |= cancel.load(Ordering::Acquire);
    log::debug!(
        "workspace discovery reason={reason} root=workspace elapsed_ms={} entries={} admitted={} excluded={} errors={} capped={} cancelled={}",
        start.elapsed().as_millis(),
        reads,
        report.files.len(),
        report.excluded,
        report.errors.len() + report.errors_omitted,
        report.limited,
        report.cancelled
    );
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_basename_and_root_patterns_prune_before_the_file_budget() {
        let root = std::env::temp_dir().join(format!(
            "discovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::create_dir_all(root.join("dist")).unwrap();
        let policy = FolderRules {
            max_scan_files: 20,
            exclude_globs: vec!["*.json".into(), "dist/**".into()],
        }
        .compile()
        .unwrap();
        assert!(policy.pruned(Path::new("dist/app.txt")));
        assert!(!policy.pruned(Path::new("nested/dist/app.txt")));
        assert!(policy.pruned(Path::new("nested/inner/file.JSON")));
        assert!(
            FolderRules {
                max_scan_files: 1,
                exclude_globs: vec!["[".into()]
            }
            .compile()
            .is_none()
        );
        for i in 0..3000 {
            fs::write(root.join(format!("{i}.json")), []).unwrap();
        }
        for i in 0..20 {
            fs::write(root.join(format!("nested/{i}.md")), []).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let report = discover(&root, &policy, &cancel, "test");
        assert!(!report.limited);
        assert_eq!((report.files.len(), report.excluded), (20, 3001));
        assert!(
            report
                .files
                .iter()
                .all(|file| file.display.ends_with(".md"))
        );
        fs::write(root.join("z.md"), []).unwrap();
        assert!(discover(&root, &policy, &cancel, "test").limited);
        cancel.store(true, Ordering::Release);
        assert!(discover(&root, &policy, &cancel, "test").cancelled);
        fs::remove_dir_all(root).unwrap();
    }
}
