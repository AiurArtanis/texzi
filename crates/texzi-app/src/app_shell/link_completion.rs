//! Source Markdown links use the editor's own IME-aware completion menu.
//! Only a syntax probe reads source. Discovery reads metadata once per
//! mounted editor, folder rules and directory generation.
use super::*;
use crate::quick_open::{Candidate, FolderRules};
use nsh_base::editor::{
    EditorCompletionItem as Item, EditorCompletionRequest as Request, EditorPosition, EditorRange,
};
use std::sync::OnceLock;
use texzi_markdown::outline::Entry;

/// One folder listing. A cancelled scan may be partial and is never reused.
#[derive(Default)]
pub(super) struct Scan {
    files: OnceLock<Vec<Candidate>>,
    cancel: AtomicBool,
}
impl Scan {
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
#[derive(Default)]
struct Index {
    key: Option<(PathBuf, FolderRules, u64)>,
    scan: Arc<Scan>,
}
impl Index {
    fn for_root(&mut self, root: PathBuf, rules: FolderRules, generation: u64) -> Arc<Scan> {
        let key = (root, rules, generation);
        if self.key.as_ref() != Some(&key) || self.scan.cancel.load(Ordering::Acquire) {
            self.key = Some(key);
            self.scan.cancel();
            self.scan = Arc::default();
        }
        self.scan.clone()
    }
}

pub(super) struct Provider {
    shell: Weak<Shell>,
    doc: Weak<Document>,
    files: RefCell<Index>,
    serial: Rc<Cell<u32>>,
}

impl Provider {
    pub(super) fn new(shell: &Rc<Shell>, doc: &Rc<Document>) -> Self {
        Self {
            shell: Rc::downgrade(shell),
            doc: Rc::downgrade(doc),
            files: RefCell::default(),
            serial: Rc::default(),
        }
    }

    pub(super) fn request(&self, req: &Request) {
        let Some((shell, doc)) = self.shell.upgrade().zip(self.doc.upgrade()) else {
            return;
        };
        self.serial.set(req.id);
        if !doc.is_markdown() || doc.source.is_composing() || doc.gate.busy() || doc.large.is_some()
        {
            return;
        }
        let Ok(snap) = doc.source.snapshot() else {
            return;
        };
        let [(anchor, head)] = snap.selections.ranges.as_slice() else {
            return;
        };
        if anchor != head
            || snap.rectangular
            || snap.rope.len_bytes() > texzi_markdown::outline::MAX_BYTES
        {
            return;
        }
        let caret = *head;
        let line = snap.rope.byte_to_line(caret);
        let start = snap.rope.line_to_byte(line);
        if line != req.position.line as usize || caret - start > 8192 {
            return;
        }
        let before = snap.rope.byte_slice(start..caret).to_string();
        let Some(at) = before.rfind("](").map(|p| p + 2) else {
            return;
        };
        let prefix = before[at..].to_owned();
        if prefix.contains([')', ']', '\n', '\r', '<', '>', '"', ':'])
            || before.encode_utf16().count() != req.position.column as usize
        {
            return;
        }
        let here = prefix.starts_with('#');
        let path = doc.path.get_untracked();
        let root = shell.root.get_untracked();
        let folder = root
            .clone()
            .or_else(|| path.as_deref()?.parent().map(Path::to_owned));
        if !here && path.is_none() {
            return;
        }
        let rules = folder.as_deref().map(|r| shell.settings.folder_rules(r));
        let generation = shell.link_index_epoch.get();
        let files = folder
            .clone()
            .zip(rules.clone())
            .map(|(r, p)| self.files.borrow_mut().for_root(r, p, generation));
        if let Some(scan) = &files {
            shell
                .link_scans
                .borrow_mut()
                .insert(doc.id, Arc::downgrade(scan));
        }
        let address = EditorRange::new(
            EditorPosition::new(line as u32, before[..at].encode_utf16().count() as u32),
            req.position,
        );
        let Ok(analysis) = doc.source.markdown_analysis() else {
            return;
        };
        let id = req.id;
        let weak = self.doc.clone();
        let window = self.shell.clone();
        let serial = self.serial.clone();
        let revision = snap.revision;
        let epoch = snap.view_epoch;
        let current = move || {
            let Some((shell, doc)) = window.upgrade().zip(weak.upgrade()) else {
                return false;
            };
            serial.get() == id
                && shell.owner.is_live()
                && !shell.modal.get()
                && !shell.handoff_pending.get()
                && shell.current().is_some_and(|d| Rc::ptr_eq(&d, &doc))
                && !doc.displayed_rich()
                && !doc.gate.busy()
                && !doc.source.is_composing()
                && doc.is_markdown()
                && doc
                    .source
                    .snapshot()
                    .is_ok_and(|s| s.revision == revision && s.view_epoch == epoch)
        };
        let weak = self.doc.clone();
        let window = self.shell.clone();
        let from = path.clone();
        let scan = folder.clone().zip(rules.clone()).zip(files);
        let rope = snap.rope;
        let opening = start + at;
        let key = req.query.clone();
        shell.owner.run(|| {
            spawn(async move {
                if !current() {
                    return;
                }
                let result = blocking(move || {
                    let raw = rope.to_string();
                    let Some(image) = syntax(&raw, opening, caret) else {
                        return vec![];
                    };
                    let rows = if here && !image {
                        analysis
                            .outline()
                            .ok()
                            .map(|(entries, _)| headings(&entries))
                            .unwrap_or_default()
                    } else if let Some(((root, rules), scan)) = scan
                        && let Some(from) = from
                        && let Some(base) = from.parent()
                    {
                        let Some(policy) = rules.compile() else {
                            return vec![];
                        };
                        let files = scan.files.get_or_init(|| {
                            crate::quick_open::discover(
                                &root,
                                &policy,
                                &scan.cancel,
                                "link-completion",
                            )
                            .files
                        });
                        paths(&root, base, files, image)
                    } else {
                        vec![]
                    };
                    matches(rows, &prefix)
                })
                .await;
                let Some((shell, doc)) = window.upgrade().zip(weak.upgrade()) else {
                    return;
                };
                let Some(api) = doc.reference.api::<EditorApi>() else {
                    return;
                };
                let window = Rc::downgrade(&shell);
                let weak = Rc::downgrade(&doc);
                let valid = move || {
                    let Some((shell, doc)) = window.upgrade().zip(weak.upgrade()) else {
                        return false;
                    };
                    current()
                        && doc.path.get_untracked() == path
                        && shell.root.get_untracked() == root
                        && shell.link_index_epoch.get() == generation
                        && folder.as_deref().map(|r| shell.settings.folder_rules(r)) == rules
                };
                if !valid() {
                    return;
                }
                let items = result
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(label, text)| {
                        let mut item = Item::new(label);
                        item.range = Some(address);
                        item.insert_text = Some(text.into());
                        item.filter_text = Some(key.clone().into());
                        item
                    })
                    .collect();
                api.present_guarded_completions(id, items, valid);
            })
        });
    }
}

// Probe the exact destination in a temporary parse. A marker in a code
// span, fenced block, comment, escaped label or Wiki link cannot qualify.
fn syntax(raw: &str, start: usize, end: usize) -> Option<bool> {
    use markdown::mdast::Node;
    if !raw.get(..start)?.ends_with("](") || end < start {
        return None;
    }
    let tail = raw.get(end..)?;
    if !tail.is_empty() && !tail.starts_with([')', '\n', '\r']) && !tail.starts_with(" \"") {
        return None;
    }
    let mut probe = raw[..start].to_owned();
    probe.push_str("texzi-link-probe");
    let stop = probe.len();
    if !tail.starts_with(')') && !tail.starts_with(" \"") {
        probe.push(')')
    }
    probe.push_str(tail);
    let root = markdown::to_mdast(&probe, &markdown::ParseOptions::gfm()).ok()?;
    let mut stack = vec![&root];
    while let Some(node) = stack.pop() {
        let Some(p) = node.position() else { continue };
        if p.start.offset >= start || p.end.offset <= stop {
            continue;
        }
        let (url, image) = match node {
            Node::Image(n) => (&n.url, true),
            Node::Link(n) => (&n.url, false),
            _ => {
                if let Some(children) = node.children() {
                    stack.extend(children)
                }
                continue;
            }
        };
        if url == "texzi-link-probe" && !probe[p.start.offset..start - 2].contains("[[") {
            return Some(image);
        }
    }
    None
}

type Row = (String, String);
fn matches(rows: Vec<Row>, prefix: &str) -> Vec<Row> {
    let query = prefix.replace('\\', "/").to_lowercase();
    let query = query.strip_prefix("./").unwrap_or(&query);
    rows.into_iter()
        .filter(|(label, value)| {
            label.to_lowercase().contains(query) || value.to_lowercase().contains(query)
        })
        .take(120)
        .collect()
}

fn encode(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('#', "%23")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('[', "%5B")
        .replace(']', "%5D")
        .replace('&', "%26")
        .replace('<', "%3C")
        .replace('>', "%3E")
}
pub(super) fn headings(entries: &[Entry]) -> Vec<Row> {
    let mut used = std::collections::HashSet::new();
    let mut rows = vec![];
    for entry in entries {
        let base = entry
            .title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase();
        if base.is_empty() {
            continue;
        }
        let mut slug = base.clone();
        let mut n = 0;
        while !used.insert(slug.clone()) {
            n += 1;
            slug = format!("{base}-{n}")
        }
        let label = if n == 0 {
            format!("#{}", entry.title)
        } else {
            format!("#{} · {}", entry.title, n + 1)
        };
        rows.push((label, format!("#{}", encode(&slug))));
    }
    rows
}

fn paths(root: &Path, base: &Path, files: &[Candidate], image: bool) -> Vec<Row> {
    let Ok(base) = base.strip_prefix(root) else {
        return vec![];
    };
    let dirs: Vec<_> = base.components().collect();
    files
        .iter()
        .filter_map(|file| {
            if !(if image {
                crate::rich_projection::wiki_images::picture_mime(&file.path).is_some()
            } else {
                is_markdown(&file.path)
            }) {
                return None;
            }
            let path = file.path.strip_prefix(root).ok()?;
            let common = dirs
                .iter()
                .zip(path.components())
                .take_while(|(a, b)| **a == *b)
                .count();
            let parts = path
                .components()
                .skip(common)
                .map(|p| {
                    p.as_os_str()
                        .to_str()
                        .filter(|name| crate::rich_projection::markdown_wiki::local_page_name(name))
                })
                .collect::<Option<Vec<_>>>()?;
            let label = format!("{}{}", "../".repeat(dirs.len() - common), parts.join("/"));
            Some((label.clone(), encode(&label)))
        })
        .collect()
}

// Ordinary authored links may go up inside the workspace, never through
// an alias or across its boundary. Decode components separately.
pub(super) fn resolve(from: &Path, workspace: Option<&Path>, href: &str) -> Option<PathBuf> {
    let parent = from.parent()?.canonicalize().ok()?;
    let root = workspace.unwrap_or(&parent).canonicalize().ok()?;
    if !parent.starts_with(&root) {
        return None;
    }
    let mut target = parent;
    for component in href.split('/') {
        match component {
            "." => continue,
            ".." if target != root => {
                target.pop();
                continue;
            }
            _ => {}
        }
        let mut bytes = Vec::with_capacity(component.len());
        let mut iter = component.bytes();
        while let Some(b) = iter.next() {
            bytes.push(if b == b'%' {
                let a = (iter.next()? as char).to_digit(16)?;
                let b = (iter.next()? as char).to_digit(16)?;
                (a * 16 + b) as u8
            } else {
                b
            });
        }
        let name = String::from_utf8(bytes).ok()?;
        if !crate::rich_projection::markdown_wiki::local_page_name(&name) {
            return None;
        }
        target.push(name);
        if crate::quick_open::linked(&target.symlink_metadata().ok()?) {
            return None;
        }
    }
    let target = target.canonicalize().ok()?;
    (target.starts_with(root) && target.is_file() && is_markdown(&target)).then_some(target)
}

pub(super) fn heading_byte(entries: &[Entry], slug: &str) -> Option<usize> {
    entries
        .iter()
        .filter(|e| !e.title.trim().is_empty())
        .zip(headings(entries))
        .find_map(|(entry, (_, href))| (href == slug).then_some(entry.content))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_is_an_authored_markdown_destination_only() {
        for (raw, want) in [
            ("[标题]()", Some(false)),
            ("![图](", Some(true)),
            ("\\[title]()", None),
            ("[[Wiki]]()", None),
            ("`[x]()`", None),
            ("~~~\n[x]()\n~~~", None),
            ("    [x]()", None),
            ("<!-- [a]() -->", None),
            ("[a](remaining)", None),
        ] {
            let start = raw.find("](").unwrap() + 2;
            assert_eq!(syntax(raw, start, start), want, "{raw}");
        }
    }
    #[test]
    fn headings_author_distinct_stable_fragments_and_open_the_corresponding_spans() {
        let raw = "# 同 名\n\n# 同 名\n\n# 同-名-1\n";
        let (entries, _) = texzi_markdown::outline::extract(raw).unwrap();
        let rows = headings(&entries);
        assert_eq!(rows[0].1, "#同-名");
        assert_eq!(rows[1].1, "#同-名-1");
        assert_eq!(rows[2].1, "#同-名-1-1");
        for (i, (_, href)) in rows.iter().enumerate() {
            assert_eq!(heading_byte(&entries, href), Some(entries[i].content));
        }
    }
    #[test]
    fn relative_paths_escape_markdown_and_never_cross_workspace_or_mix_images() {
        let root = std::env::temp_dir().join(format!("reading-links-{}", std::process::id()));
        let notes = root.join("notes");
        let images = root.join("assets");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&images).unwrap();
        let from = notes.join("draft.md");
        let md = images.join("中文 空(#%).md");
        let png = images.join("猫.png");
        std::fs::write(&md, "").unwrap();
        let items = [md.clone(), png].map(|path| Candidate {
            path,
            display: String::new(),
        });
        let rows = paths(&root, &notes, &items, false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "../assets/中文%20空%28%23%25%29.md");
        assert_eq!(
            resolve(&from, Some(&root), &rows[0].1),
            Some(md.canonicalize().unwrap())
        );
        assert_eq!(resolve(&from, None, &rows[0].1), None);
        assert_eq!(
            resolve(&from, Some(&root), "%2E%2E/assets/中文%20空%28%23%25%29.md"),
            None
        );
        assert_eq!(
            paths(&root, &notes, &items, true),
            vec![("../assets/猫.png".into(), "../assets/猫.png".into())]
        );
        std::fs::remove_file(md).unwrap();
        for p in [notes, images, root] {
            std::fs::remove_dir(p).unwrap();
        }
    }
    #[test]
    fn continuous_requests_share_discovery_only_until_rules_or_generation_change() {
        let mut index = Index::default();
        let mut key = FolderRules::default();
        let get = |index: &mut Index, key: &FolderRules, n| {
            index.for_root("library".into(), key.clone(), n)
        };
        let old = get(&mut index, &key, 1);
        assert!(Arc::ptr_eq(&old, &get(&mut index, &key, 1)));
        key.exclude_globs.push("private/**".into());
        let next = get(&mut index, &key, 1);
        assert!(!Arc::ptr_eq(&old, &next));
        assert!(!Arc::ptr_eq(&next, &get(&mut index, &key, 2)));
    }
}
