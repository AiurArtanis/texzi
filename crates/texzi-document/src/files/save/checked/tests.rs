use super::*;
use crate::files::{
    paged::FileSource,
    save::{
        ExistingSaveTarget, OriginalSaveAlias, create_temp, replace_with_backup,
        write_original_alias_with_identity, write_with_identity,
    },
};
use std::{fs, io::Write};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let path =
            std::env::temp_dir().join(format!("texzi-commit-{:032x}", u128::from_ne_bytes(id)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timing {
    NoChange,
    ChangedAtCommit,
    ReplacedAgain,
    EditedAgain,
    OccupiedDuringRestore,
    BackupUnavailable,
    BackupInUse,
}

#[test]
fn real_replace_conflicts_preserve_the_verified_occupants_and_clean_staging() {
    const BYTES: &[u8] = b"ours";
    for timing in [
        Timing::NoChange,
        Timing::ChangedAtCommit,
        Timing::ReplacedAgain,
        Timing::EditedAgain,
        Timing::OccupiedDuringRestore,
        Timing::BackupUnavailable,
        Timing::BackupInUse,
    ] {
        let dir = Directory::new();
        let target = dir.0.join("目标.txt");
        let original = dir.0.join("previous");
        fs::write(&target, b"original").unwrap();
        let previous = FileSource::open_for_writeback(&target).unwrap();
        let (mut temp, mut file) = create_temp(&dir.0).unwrap();
        file.write_all(BYTES).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let stage_path = temp.path.clone();
        let staged = Staged::pin(&stage_path, super::Contents::Bytes(BYTES), false).unwrap();
        previous.verify_path(&target).unwrap();
        if timing != Timing::NoChange {
            fs::rename(&target, &original).unwrap();
            fs::write(&target, b"external-v1").unwrap();
        }
        let backup = replace_with_backup(&target, &stage_path).unwrap();
        temp.cleanup = false;
        assert_eq!(fs::read(&target).unwrap(), BYTES);
        let _blocking_reader = (timing == Timing::BackupInUse).then(|| {
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&backup)
                .unwrap()
        });
        match timing {
            Timing::ReplacedAgain => {
                fs::rename(&target, dir.0.join("prior-publication")).unwrap();
                fs::write(&target, BYTES).unwrap(); // same bytes, different identity
            }
            Timing::EditedAgain => fs::write(&target, b"edit").unwrap(), // same identity and length
            Timing::BackupUnavailable => fs::rename(&backup, dir.0.join("moved-by-other")).unwrap(),
            _ => {}
        }
        let result = if timing == Timing::OccupiedDuringRestore {
            // The production handoff already holds the displaced object. Insert another
            // occupant after withdrawal; the actual handle rename must refuse to replace it.
            let displaced = delete_handle(&backup, FILE_READ_ATTRIBUTES).unwrap();
            let witness = Witness::new(displaced.try_clone().unwrap(), false).unwrap();
            assert!(still_at(&witness, &backup));
            assert!(staged.withdraw_if_unchanged(&target).unwrap());
            drop(staged);
            fs::write(&target, b"external-v2").unwrap();
            Err(restore_displaced(
                &target,
                &backup,
                &displaced,
                &witness,
                BYTES.len(),
                Ok(true),
            ))
        } else {
            staged.confirm(&target, &backup, Previous::Source(&previous))
        };
        // At the CLI boundary convert::one drops its pinned input/output handles.
        // Windows removes a delete-pending backup name when the last one closes.
        drop(previous);
        drop(temp);
        assert!(!stage_path.exists(), "{timing:?}");
        if timing == Timing::NoChange {
            result.unwrap();
            assert_eq!(fs::read(&target).unwrap(), BYTES);
            assert!(!backup.exists());
            println!(
                "{timing:?}: written={} target={} content=ours backup=absent staging=absent",
                BYTES.len(),
                path_label(&target)
            );
            continue;
        }
        let error = result.unwrap_err();
        let conflict = error
            .get_ref()
            .unwrap()
            .downcast_ref::<PostReplaceConflict>()
            .unwrap();
        assert_eq!(conflict.bytes_written, BYTES.len(), "{timing:?}");
        assert_eq!(fs::read(&original).unwrap(), b"original");
        match timing {
            Timing::ChangedAtCommit => {
                assert_eq!(conflict.recovery_state, "restored_to_target");
                assert_eq!(conflict.recovery_path.as_ref(), Some(&target));
                assert_eq!(fs::read(&target).unwrap(), b"external-v1");
                assert!(!backup.exists());
            }
            Timing::BackupUnavailable | Timing::BackupInUse => {
                assert_eq!(conflict.recovery_state, "location_unconfirmed");
                assert!(conflict.recovery_path.is_none());
                assert_eq!(fs::read(&target).unwrap(), BYTES);
                let external_file = if timing == Timing::BackupUnavailable {
                    dir.0.join("moved-by-other")
                } else {
                    backup.clone()
                };
                assert_eq!(fs::read(external_file).unwrap(), b"external-v1");
            }
            _ => {
                assert_eq!(conflict.recovery_state, "preserved_backup");
                assert_eq!(conflict.recovery_path.as_ref(), Some(&backup));
                assert!(error.to_string().contains(&path_label(&backup)));
                assert_eq!(fs::read(&backup).unwrap(), b"external-v1");
                let current: &[u8] = match timing {
                    Timing::ReplacedAgain => BYTES,
                    Timing::EditedAgain => b"edit",
                    _ => b"external-v2",
                };
                assert_eq!(fs::read(&target).unwrap(), current);
            }
        }
        println!(
            "{timing:?}: written={} target={} content={:?} recovery={} verified_path={:?} backup={} content={:?} staging=absent",
            conflict.bytes_written,
            path_label(&target),
            fs::read_to_string(&target).unwrap(),
            conflict.recovery_state,
            conflict.recovery_path,
            path_label(&backup),
            fs::read_to_string(&backup).ok()
        );
    }
}

#[test]
fn a_reused_backup_name_does_not_establish_a_recovery_location() {
    let dir = Directory::new();
    let backup = dir.0.join("backup");
    fs::write(&backup, b"v1").unwrap();
    let witness = Witness::new(identity_file(&backup).unwrap(), false).unwrap();
    fs::rename(&backup, dir.0.join("moved-by-other")).unwrap();
    fs::write(&backup, b"other occupant").unwrap();
    assert!(backup.exists());
    assert!(!still_at(&witness, &backup));
}

#[test]
fn ordinary_save_with_identity_keeps_its_baseline_and_no_overwrite_rules() {
    let dir = Directory::new();
    let path = dir.0.join("常规稿.md");
    let created = write_with_identity(&path, b"base!", None).unwrap();
    let first_id = exact_identity_at(&path).unwrap();
    assert_eq!(created, Some(first_id));

    assert!(write_with_identity(&path, b"unwanted", None).is_err());
    assert!(write_with_identity(&path, b"unwanted", Some(b"wrong")).is_err());
    assert_eq!(exact_identity_at(&path).unwrap(), first_id);
    assert_eq!(fs::read(&path).unwrap(), b"base!");

    let saved = write_with_identity(&path, b"saved", Some(b"base!")).unwrap();
    let next_id = exact_identity_at(&path).unwrap();
    assert_eq!(saved, Some(next_id));
    assert_ne!(first_id, next_id);
    assert_eq!(fs::read(&path).unwrap(), b"saved");

    let overwrite = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let overwritten = overwrite
        .write_with_identity(&path, b"confirmed")
        .unwrap()
        .unwrap();
    assert_eq!(overwritten, exact_identity_at(&path).unwrap());
    assert_ne!(overwritten, next_id);
    drop(overwrite);

    let canonical = path.canonicalize().unwrap();
    let alias = OriginalSaveAlias::pin(&path, &canonical).unwrap();
    assert!(write_original_alias_with_identity(&canonical, b"bad", b"stale", &alias).is_err());
    assert_eq!(exact_identity_at(&path).unwrap(), overwritten);
    assert_eq!(fs::read(&path).unwrap(), b"confirmed");
    let aliased = write_original_alias_with_identity(&canonical, b"aliased", b"confirmed", &alias)
        .unwrap()
        .unwrap();
    assert_eq!(aliased, exact_identity_at(&path).unwrap());
    assert_ne!(aliased, overwritten);
    drop(alias);

    let reopened = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let guarded = reopened
        .write_expected(&path, b"guarded", aliased, b"aliased")
        .unwrap();
    assert_eq!(guarded, exact_identity_at(&path).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"guarded");
    drop(reopened);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn guarded_save_refuses_the_losing_baseline_after_an_independent_save() {
    const ORIGINAL: &[u8] = b"base!";
    const FIRST: &[u8] = b"first";
    const SECOND: &[u8] = b"other";
    let dir = Directory::new();
    let path = dir.0.join("两份草稿.md");
    fs::write(&path, ORIGINAL).unwrap();
    let original = exact_identity_at(&path).unwrap();
    let first = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let second = ExistingSaveTarget::pin(&path).unwrap().unwrap();

    let saved = first
        .write_expected(&path, FIRST, original, ORIGINAL)
        .unwrap();
    assert_ne!(saved, original);
    assert_eq!(saved, exact_identity_at(&path).unwrap());
    let error = second
        .write_expected(&path, SECOND, original, ORIGINAL)
        .unwrap_err();
    assert!(error.to_string().contains("磁盘文件已被替换"));
    assert_eq!(fs::read(&path).unwrap(), FIRST);
    assert_eq!(exact_identity_at(&path).unwrap(), saved);
    drop((first, second));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn guarded_save_recovers_the_committed_winner_when_both_saves_validated() {
    const ORIGINAL: &[u8] = b"base!";
    const FIRST: &[u8] = b"first";
    const SECOND: &[u8] = b"other";
    let dir = Directory::new();
    let path = dir.0.join("两份草稿.md");
    fs::write(&path, ORIGINAL).unwrap();
    let original = exact_identity_at(&path).unwrap();
    let first = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let second = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let mut saved = None;
    let error = second
        .write_expected_with(&path, SECOND, original, ORIGINAL, |target, staging| {
            // The second request has already validated. Publish the first
            // request before the kernel uses the second one's target path.
            saved = Some(first.write_expected(&path, FIRST, original, ORIGINAL)?);
            replace_with_backup(target, staging)
        })
        .unwrap_err();
    let conflict = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<PostReplaceConflict>())
        .unwrap();
    assert_eq!(conflict.bytes_written, SECOND.len());
    assert_eq!(conflict.recovery_state, "restored_to_target");
    assert_eq!(Some(exact_identity_at(&path).unwrap()), saved);
    assert_eq!(fs::read(&path).unwrap(), FIRST);
    drop((first, second));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn guarded_save_compares_both_identity_and_bytes() {
    const ORIGINAL: &[u8] = b"base!";
    let dir = Directory::new();
    let path = dir.0.join("原稿.md");
    let removed = dir.0.join("former.md");
    fs::write(&path, ORIGINAL).unwrap();
    let original = exact_identity_at(&path).unwrap();
    fs::rename(&path, &removed).unwrap();
    fs::write(&path, ORIGINAL).unwrap();
    let replacement = exact_identity_at(&path).unwrap();
    assert_ne!(replacement, original);

    let pin = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let error = pin
        .write_expected(&path, b"ours!", original, ORIGINAL)
        .unwrap_err();
    assert!(error.to_string().contains("磁盘文件已被替换"));
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    assert_eq!(exact_identity_at(&path).unwrap(), replacement);
    drop(pin);

    fs::write(&path, b"other").unwrap();
    assert_eq!(exact_identity_at(&path).unwrap(), replacement);
    let pin = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let error = pin
        .write_expected(&path, b"ours!", replacement, ORIGINAL)
        .unwrap_err();
    assert!(error.to_string().contains("磁盘文件已被修改"));
    assert_eq!(fs::read(&path).unwrap(), b"other");
    assert_eq!(fs::read(&removed).unwrap(), ORIGINAL);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn guarded_save_recovers_a_same_byte_replacement_at_commit() {
    const ORIGINAL: &[u8] = b"base!";
    let dir = Directory::new();
    let path = dir.0.join("原稿.md");
    let removed = dir.0.join("former.md");
    fs::write(&path, ORIGINAL).unwrap();
    let original = exact_identity_at(&path).unwrap();
    let pin = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let mut external = None;

    let error = pin
        .write_expected_with(&path, b"ours!", original, ORIGINAL, |target, staging| {
            fs::rename(target, &removed)?;
            fs::write(target, ORIGINAL)?;
            external = Some(exact_identity_at(target)?);
            replace_with_backup(target, staging)
        })
        .unwrap_err();
    let conflict = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<PostReplaceConflict>())
        .unwrap();
    assert_eq!(conflict.bytes_written, ORIGINAL.len());
    assert_eq!(conflict.recovery_state, "restored_to_target");
    assert_eq!(conflict.recovery_path, Some(path.canonicalize().unwrap()));
    assert_ne!(external, Some(original));
    assert_eq!(Some(exact_identity_at(&path).unwrap()), external);
    assert_eq!(exact_identity_at(&removed).unwrap(), original);
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn guarded_save_receipt_keeps_its_staged_identity_if_the_path_changes_again() {
    const ORIGINAL: &[u8] = b"base!";
    const SAVED: &[u8] = b"ours!";
    let dir = Directory::new();
    let path = dir.0.join("原稿.md");
    let published = dir.0.join("published.md");
    fs::write(&path, ORIGINAL).unwrap();
    let original = exact_identity_at(&path).unwrap();
    let pin = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    let saved = pin
        .write_expected_with(&path, SAVED, original, ORIGINAL, |target, staging| {
            let backup = replace_with_backup(target, staging)?;
            fs::rename(target, &published)?;
            fs::write(target, SAVED)?;
            Ok(backup)
        })
        .unwrap();
    drop(pin);

    assert_eq!(exact_identity_at(&published).unwrap(), saved);
    assert_ne!(exact_identity_at(&path).unwrap(), saved);
    assert_eq!(fs::read(&path).unwrap(), SAVED);
    let reopened = ExistingSaveTarget::pin(&path).unwrap().unwrap();
    assert!(
        reopened
            .write_expected(&path, b"again", saved, SAVED)
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), SAVED);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}
