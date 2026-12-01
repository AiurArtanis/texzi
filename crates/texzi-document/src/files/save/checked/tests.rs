use super::*;
use crate::files::save::{create_temp, replace_with_backup};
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
        let staged = Staged::pin(&stage_path, BYTES).unwrap();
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
            let witness = Handle::from_file(displaced.try_clone().unwrap()).unwrap();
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
            staged.confirm(&target, &backup, &previous)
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
    let witness = identity_at(&backup).unwrap();
    fs::rename(&backup, dir.0.join("moved-by-other")).unwrap();
    fs::write(&backup, b"other occupant").unwrap();
    assert!(backup.exists());
    assert!(!still_at(&witness, &backup));
}
