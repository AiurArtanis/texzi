use super::*;
use texzi_document::{
    BulkPart, PreparedBulk, PreparedBulkBuilder, Snapshot, files::save::SaveFileIdentity,
};

#[derive(Clone)]
pub(in crate::app_shell::sidebar_search) struct Draft {
    pub(in crate::app_shell::sidebar_search) id: u64,
    pub(in crate::app_shell::sidebar_search) path: PathBuf,
    pub(in crate::app_shell::sidebar_search) snapshot: Snapshot,
    pub(in crate::app_shell::sidebar_search) dirty: bool,
    identity: Option<SaveFileIdentity>,
    original: Option<Arc<[u8]>>,
}
impl Draft {
    pub(in crate::app_shell::sidebar_search) fn unnamed(&self) -> bool {
        self.original.is_none()
    }
    pub(in crate::app_shell::sidebar_search) fn matches(
        &self,
        path: &Path,
        identity: Option<SaveFileIdentity>,
    ) -> bool {
        self.path == path || identity.is_some() && self.identity == identity
    }
    fn baseline(&self, root: &Path, cancel: &AtomicBool) -> Result<(), Skip> {
        let Some(original) = self.original.as_ref() else {
            return Ok(());
        };
        if !below_root(root, &self.path) {
            return Err(Skip::Changed);
        }
        if fs::metadata(&self.path)
            .map_err(|_| Skip::Changed)?
            .permissions()
            .readonly()
        {
            return Err(Skip::Unavailable);
        }
        let source = FileSource::open(&self.path).map_err(|_| Skip::Changed)?;
        if self.identity.is_none()
            || source.save_identity().ok() != self.identity
            || source
                .complete_bytes(FOLDER_SEARCH_BYTES as u64, cancel)
                .map_err(|_| Skip::Changed)?
                .as_slice()
                != original.as_ref()
            || source.verify_path(&self.path).is_err()
        {
            return Err(Skip::Changed);
        }
        Ok(())
    }
}

pub(in crate::app_shell::sidebar_search) fn capture(shell: &Shell, root: &Path) -> Vec<Draft> {
    shell.docs.with_untracked(|docs| {
        docs.iter()
            .filter(|d| d.editable_body_ready())
            .filter_map(|doc| {
                let named = doc.path.get_untracked();
                let original = doc.source.recovery_format().1;
                if named.is_some() != original.is_some() {
                    return None;
                }
                let path = named.unwrap_or_else(|| {
                    root.join(format!("<{} · {}>", doc.untitled_name(), doc.id))
                });
                let (snapshot, _) = doc.source.search_snapshot().ok()?;
                Some(Draft {
                    id: doc.id,
                    path,
                    snapshot,
                    dirty: doc.source.is_dirty().unwrap_or(true),
                    identity: doc.source.save_baseline_identity(),
                    original,
                })
            })
            .collect()
    })
}

pub(super) struct Plan {
    pub(in crate::app_shell::sidebar_search) draft: Draft,
    pub(in crate::app_shell::sidebar_search) hits: usize,
    bulk: PreparedBulk,
}

pub(super) fn plan(
    root: &Path,
    draft: Draft,
    hits: &[SearchHit],
    query: &str,
    flags: Flags,
    template: &str,
    cancel: Arc<AtomicBool>,
) -> Result<Plan, Skip> {
    draft.baseline(root, &cancel)?;
    let revision = draft.snapshot.revision.0;
    let rope = draft.snapshot.body.source();
    let stamp = FileStamp::new(rope);
    if hits.is_empty()
        || hits.iter().any(|h| {
            !h.stamp
                .as_deref()
                .is_some_and(|s| s.draft == Some((draft.id, revision)) && s.digest == stamp.digest)
        })
    {
        return Err(Skip::Stale);
    }
    let mut selected: BTreeSet<_> = hits
        .iter()
        .map(|h| (h.source_match.start, h.source_match.end))
        .collect();
    let mut builder = PreparedBulkBuilder::new(draft.snapshot.clone(), cancel.clone());
    if flags.regex {
        let budget = Budget::new(&cancel);
        let subject = RegexSubject::stage(rope, &budget).map_err(|_| Skip::Unavailable)?;
        let result = subject.replacements(
            RegexQuery {
                pattern: query,
                options: flags.options,
                scope: &Scope::Document,
            },
            template,
            None,
            &budget,
            |r, repl| {
                if !selected.remove(&(r.start, r.end)) {
                    return Ok(());
                }
                builder.replace(
                    r,
                    repl.pieces().map(|p| match p {
                        Piece::Text(t) => BulkPart::Literal(t),
                        Piece::Source(r) => BulkPart::Original(r),
                    }),
                )
            },
        );
        subject.retire();
        result.map_err(|_| Skip::Unavailable)?;
    } else {
        let matcher = Literal::try_new(query, flags.options, || cancel.load(Ordering::Acquire))
            .map_err(|_| Skip::Unavailable)?
            .ok_or(Skip::Stale)?;
        let result = matcher
            .scan(
                rope,
                0,
                &Scope::Document,
                || cancel.load(Ordering::Acquire),
                |r| {
                    if selected.remove(&(r.start, r.end))
                        && builder.replace(r, [BulkPart::Literal(template)]).is_err()
                    {
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                },
            )
            .map_err(|_| Skip::Unavailable)?;
        if result.is_break() {
            return Err(Skip::Unavailable);
        }
    }
    if !selected.is_empty() {
        return Err(Skip::Stale);
    }
    let bulk = builder.finish().map_err(|_| Skip::Unavailable)?;
    if !bulk.has_changes() {
        return Err(Skip::Unavailable);
    }
    Ok(Plan {
        draft,
        hits: hits.len(),
        bulk,
    })
}

impl Plan {
    pub(super) async fn apply(self, shell: &Rc<Shell>, search: &SearchTicket) -> Result<(), Skip> {
        let draft = self.draft.clone();
        let root = search.root.clone();
        blocking(move || draft.baseline(&root, &AtomicBool::new(false)))
            .await
            .map_err(|_| Skip::Unavailable)??;
        if !search.current(shell)
            || shell.modal.get()
            || shell.saving_explicitly.get()
            || shell.auto_saving.get() == Some(self.draft.id)
        {
            return Err(Skip::Stale);
        }
        let doc = shell
            .docs
            .with_untracked(|docs| docs.iter().find(|doc| doc.id == self.draft.id).cloned())
            .ok_or(Skip::Stale)?;
        let path = doc.path.get_untracked();
        if path.as_deref() != (!self.draft.unnamed()).then_some(self.draft.path.as_path())
            || !doc.editable_body_ready()
            || doc.source.save_baseline_identity() != self.draft.identity
        {
            return Err(Skip::Stale);
        }
        let busy = |d: &Document| d.source.is_composing() || d.gate.busy();
        if busy(&doc)
            || shell
                .split
                .get_untracked()
                .is_some_and(|other| other.id == doc.id && busy(&other))
        {
            return Err(Skip::Unavailable);
        }
        let (current, epoch) = doc.source.search_snapshot().map_err(|_| Skip::Stale)?;
        if current.revision != self.draft.snapshot.revision
            || !Arc::ptr_eq(&current.body, &self.draft.snapshot.body)
        {
            return Err(Skip::Stale);
        }
        match doc.source.submit_find_replace(epoch, self.bulk) {
            Ok(true) => {
                doc.auto_save.protect_revision(doc.source.dirty_revision());
                Ok(())
            }
            _ => Err(Skip::Stale),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_only_matches_share_one_revision_undo_and_never_touch_disk() {
        let runtime = nsh_core::element::Runtime::default();
        let _enter = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-draft-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("memory.md");
        fs::write(&path, b"disk").unwrap();
        let editor = NativeView::fixture("木cat\r\ncat\ncat");
        let other = editor.sibling_source().unwrap();
        let (snapshot, epoch) = editor.search_snapshot().unwrap();
        let draft = Draft {
            id: 3,
            path: path.clone(),
            snapshot,
            dirty: true,
            identity: Some(FileSource::open(&path).unwrap().save_identity().unwrap()),
            original: Some(Arc::from(&b"disk"[..])),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let mut result = scan_documents(
            root.clone(),
            "cat".into(),
            Flags::default(),
            cancel.clone(),
            Default::default(),
            None,
            vec![draft.clone()],
        );
        assert_eq!(result.hits.len(), 3);
        result.hits.remove(1);
        let prepare = || {
            plan(
                &root,
                draft.clone(),
                &result.hits,
                "cat",
                Flags::default(),
                "新",
                cancel.clone(),
            )
        };
        let first = prepare().unwrap();
        let stale = prepare().unwrap();
        assert!(editor.submit_find_replace(epoch, first.bulk).unwrap());
        assert!(editor.submit_find_replace(epoch, stale.bulk).is_err());
        assert_eq!(
            other.search_snapshot().unwrap().0.body.to_utf8(),
            "木新\r\ncat\n新".as_bytes()
        );
        let current = other.snapshot().unwrap();
        other
            .history(current.revision, current.view_epoch, true)
            .unwrap();
        assert_eq!(
            editor.search_snapshot().unwrap().0.body.to_utf8(),
            "木cat\r\ncat\ncat".as_bytes()
        );
        assert_eq!(fs::read(&path).unwrap(), b"disk");
        fs::write(&path, b"edit").unwrap();
        assert!(matches!(prepare(), Err(Skip::Changed)));
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
