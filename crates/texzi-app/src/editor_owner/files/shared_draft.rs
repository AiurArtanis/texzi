//! Durable first-save coordination for the independent buffers of one draft.
use super::{save::SaveFileIdentity, shared_save};
use crate::tab_transfer::Token;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const ROOT: &str = "shared-drafts-v1";
const VERSION: u8 = 1;
const MAX_PATH_UNITS: usize = 32_767;
const MAX_RECORD_BYTES: u64 = 256 * 1024;
const LOCK_WAIT: Duration = Duration::from_millis(250);

pub(super) type DraftId = Token;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    draft: DraftId,
    state: State,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum State {
    Unbound,
    Pending {
        target: Vec<u16>,
    },
    Bound {
        target: Vec<u16>,
        volume: u64,
        file: [u8; 16],
    },
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn bad_record() -> io::Error {
    invalid("无法核对共享草稿的保存记录，已保留草稿。")
}

fn uncertain() -> io::Error {
    io::Error::other("同一草稿上次保存的结果无法确认，已保留草稿。")
}

fn used_target() -> io::Error {
    io::Error::new(
        ErrorKind::AlreadyExists,
        "另一窗口已将同一草稿保存到此文件。已保留草稿，请另存为其他文件。",
    )
}

pub(super) fn pin_directory(path: &Path) -> io::Result<File> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || !shared_save::ordinary(&metadata) {
        return Err(invalid("无法核对共享草稿的目录。"));
    }
    Ok(file)
}

#[derive(PartialEq, Eq)]
struct RecordImage {
    identity: SaveFileIdentity,
    bytes: Vec<u8>,
}

impl RecordImage {
    fn read(path: &Path) -> io::Result<Self> {
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || !shared_save::ordinary(&metadata)
            || metadata.len() > MAX_RECORD_BYTES
        {
            return Err(bad_record());
        }
        let identity = SaveFileIdentity::of(&file)?;
        let mut bytes = Vec::new();
        file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != metadata.len() {
            return Err(bad_record());
        }
        Ok(Self { identity, bytes })
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_DENIAL: std::cell::RefCell<Option<Box<dyn FnOnce(&Path, &Path)>>> = const { std::cell::RefCell::new(None) };
}

struct Slot {
    directory: PathBuf,
    id: DraftId,
    // Keep every directory from the verified profile to the slot pinned against rename.
    _directories: [File; 4],
}

impl Slot {
    fn open(profile: &Path, id: &DraftId, create: bool) -> io::Result<Self> {
        if !profile.is_absolute() || Token::parse(id.as_str()).is_none() {
            return Err(bad_record());
        }
        // The input can use an ordinary drive spelling and the result a verbatim spelling.
        let profile = shared_save::checked_directory(profile)?;
        let profile_pin = pin_directory(&profile)?;
        let texzi =
            shared_save::profile_directory(&profile, "texzi", create)?.ok_or_else(bad_record)?;
        let texzi_pin = pin_directory(&texzi)?;
        let root = shared_save::profile_directory(&texzi, ROOT, create)?.ok_or_else(bad_record)?;
        let root_pin = pin_directory(&root)?;
        let directory = root.join(id.as_str());
        if create {
            fs::create_dir(&directory)?;
        }
        let slot_pin = pin_directory(&directory)?;
        if shared_save::checked_directory(&directory)?.as_os_str() != directory.as_os_str() {
            return Err(bad_record());
        }
        Ok(Self {
            directory,
            id: id.clone(),
            _directories: [profile_pin, texzi_pin, root_pin, slot_pin],
        })
    }

    fn lock_file(&self, create: bool) -> io::Result<File> {
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(create)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.directory.join("lock"))?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || !shared_save::ordinary(&metadata) || metadata.len() != 0 {
            return Err(bad_record());
        }
        if create {
            file.sync_all()?;
        }
        Ok(file)
    }

    fn lock(&self) -> io::Result<File> {
        let file = self.lock_file(false)?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        ErrorKind::WouldBlock,
                        "另一窗口正在保存同一草稿，请稍后重试。",
                    ));
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    fn state(&self) -> io::Result<(State, RecordImage)> {
        let image = RecordImage::read(&self.directory.join("claim.json"))?;
        let record: Record = serde_json::from_slice(&image.bytes).map_err(|_| bad_record())?;
        if record.version != VERSION || record.draft != self.id {
            return Err(bad_record());
        }
        match &record.state {
            State::Pending { target } => {
                decode_target(target)?;
            }
            State::Bound { target, file, .. } => {
                decode_target(target)?;
                if *file == [0; 16] {
                    return Err(bad_record());
                }
            }
            State::Unbound => {}
        }
        Ok((record.state, image))
    }

    fn publish(
        &self,
        state: State,
        previous: Option<&RecordImage>,
        verify_target: impl Fn() -> io::Result<bool>,
    ) -> io::Result<RecordImage> {
        let bytes = serde_json::to_vec(&Record {
            version: VERSION,
            draft: self.id.clone(),
            state,
        })?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(bad_record());
        }
        let staging = self.directory.join(format!("{}.tmp", Token::random()?));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&staging)?;
        let prepared = file
            .write_all(&bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| SaveFileIdentity::of(&file));
        drop(file);
        let identity = prepared.inspect_err(|_| {
            let _ = fs::remove_file(&staging);
        })?;
        let staged = RecordImage { identity, bytes };
        let path = self.directory.join("claim.json");
        let source: Vec<u16> = staging.as_os_str().encode_wide().chain([0]).collect();
        let target: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let flags = MOVEFILE_WRITE_THROUGH
            | if previous.is_some() {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        let publish = || {
            // SAFETY: Both paths are live, NUL-terminated buffers in this pinned directory.
            if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        };
        let result = publish().or_else(|mut error| {
            // A reader can still deny the second MoveFileExW. Keep both waits
            // under one deadline on the save worker, with the draft lock held.
            // Only retry this private rename, never the document write.
            let Some(old) = previous else {
                return Err(error);
            };
            let started = Instant::now();
            let limit = Duration::from_millis(100);
            for delay in [Duration::from_millis(15), Duration::from_millis(25)] {
                if error.raw_os_error() != Some(5) || started.elapsed() >= limit {
                    break;
                }
                #[cfg(test)]
                AFTER_DENIAL.with(|hook| {
                    if let Some(run) = hook.take() {
                        run(&path, &staging);
                    }
                });
                if started.elapsed() + delay >= limit {
                    break;
                }
                std::thread::sleep(delay);
                if started.elapsed() >= limit {
                    break;
                }
                if !verify_target()?
                    || RecordImage::read(&path)? != *old
                    || RecordImage::read(&staging)? != staged
                {
                    return Err(uncertain());
                }
                if started.elapsed() >= limit {
                    break;
                }
                match publish() {
                    Ok(()) => return Ok(()),
                    Err(next) => error = next,
                }
            }
            Err(error)
        });
        if result.is_err() && RecordImage::read(&staging).is_ok_and(|image| image == staged) {
            let _ = fs::remove_file(staging);
        }
        result.map(|()| staged)
    }
}

pub(super) fn register(profile: &Path, id: &DraftId) -> io::Result<()> {
    let slot = Slot::open(profile, id, true)?;
    let _lock = slot.lock_file(true)?;
    slot.publish(State::Unbound, None, || Ok(false)).map(drop)
}

pub(super) fn validate(profile: &Path, id: &DraftId) -> io::Result<()> {
    let slot = Slot::open(profile, id, false)?;
    let _lock = slot.lock_file(false)?;
    slot.state()?;
    Ok(())
}

// Ordinal Windows case comparison is exposed without enabling the unrelated NLS bindings.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CompareStringOrdinal(a: *const u16, alen: i32, b: *const u16, blen: i32, ignore: i32)
    -> i32;
}

fn same_path(a: &Path, b: &Path) -> io::Result<bool> {
    let a: Vec<u16> = a.as_os_str().encode_wide().collect();
    let b: Vec<u16> = b.as_os_str().encode_wide().collect();
    // SAFETY: The inputs are live arrays, read by their bounded explicit lengths.
    match unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) }
    {
        0 => Err(io::Error::last_os_error()),
        2 => Ok(true),
        _ => Ok(false),
    }
}

fn encode_target(path: &Path) -> io::Result<Vec<u16>> {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let leaf = path.file_name().ok_or_else(bad_record)?;
    if !path.is_absolute()
        || units.len() > MAX_PATH_UNITS
        || units.contains(&0)
        || leaf.encode_wide().any(|c| c == b':' as u16)
        || leaf
            .encode_wide()
            .last()
            .is_some_and(|last| last == b'.' as u16 || last == b' ' as u16)
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid("无法核对共享草稿的保存位置。"));
    }
    Ok(units)
}

// The original leaf can disappear while the picker is open. Resolve only
// parents and keep the selected parent pinned until create-only publication.
pub(super) fn protected_copy_target(
    original: Option<&Path>,
    selected: &Path,
) -> io::Result<(PathBuf, File)> {
    encode_target(selected)?;
    let parent = selected.parent().ok_or_else(bad_record)?.canonicalize()?;
    let pin = pin_directory(&parent)?;
    let leaf = selected.file_name().ok_or_else(bad_record)?;
    if let Some(original) = original {
        encode_target(original)?;
        if same_path(
            Path::new(leaf),
            Path::new(original.file_name().ok_or_else(bad_record)?),
        )? {
            let old_parent = original.parent().ok_or_else(bad_record)?.canonicalize()?;
            if same_path(&old_parent, &parent)? {
                return Err(invalid("不能写入原文件位置"));
            }
        }
    }
    Ok((parent.join(leaf), pin))
}

fn decode_target(units: &[u16]) -> io::Result<PathBuf> {
    let path = PathBuf::from(OsString::from_wide(units));
    encode_target(&path)?;
    Ok(path)
}

fn open_target(path: &Path) -> io::Result<Option<File>> {
    let file = match File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || !shared_save::ordinary(&metadata) {
        return Err(invalid("无法核对共享草稿的保存文件。"));
    }
    Ok(Some(file))
}

fn target_identity(path: &Path) -> io::Result<Option<SaveFileIdentity>> {
    open_target(path)?
        .as_ref()
        .map(SaveFileIdentity::of)
        .transpose()
}

enum OriginalTarget {
    Absent,
    Present(SaveFileIdentity, Option<[u8; 32]>),
}

impl OriginalTarget {
    fn capture(path: &Path) -> io::Result<Self> {
        let Some(mut file) = open_target(path)? else {
            return Ok(Self::Absent);
        };
        let identity = SaveFileIdentity::of(&file)?;
        // A very large overwritten file can still be saved, but it cannot be used as
        // a bounded witness for releasing an unsuccessful reservation.
        if file.metadata()?.len() > texzi_document::MAX_EDIT_BYTES {
            return Ok(Self::Present(identity, None));
        }
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        Ok(Self::Present(identity, Some(digest.finalize().into())))
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Absent, Self::Absent) => true,
            (Self::Present(id, Some(hash)), Self::Present(other_id, Some(other_hash))) => {
                id == other_id && hash == other_hash
            }
            _ => false,
        }
    }
}

pub(super) struct SaveClaim {
    slot: Slot,
    target: PathBuf,
    before: Option<(OriginalTarget, RecordImage)>,
    _target_parent: File,
    _lock: File,
}

impl SaveClaim {
    pub(super) fn acquire(profile: &Path, id: &DraftId, target: &Path) -> io::Result<Self> {
        encode_target(target)?;
        let slot = Slot::open(profile, id, false)?;
        let lock = slot.lock()?;
        let (state, current) = slot.state()?;
        let parent = target.parent().ok_or_else(bad_record)?.canonicalize()?;
        let target_parent = pin_directory(&parent)?;
        let literal = parent.join(target.file_name().ok_or_else(bad_record)?);
        let target = match open_target(&literal)? {
            // Keep the existing leaf pinned while resolving its actual spelling.
            Some(_file) => literal.canonicalize()?,
            None => literal,
        };
        let units = encode_target(&target)?;
        let before = match state {
            State::Pending { target: previous } => {
                let previous = decode_target(&previous)?;
                if same_path(&previous, &target)? {
                    return Err(uncertain());
                }
                let pending_file = target_identity(&previous)?;
                if let Some(identity) = target_identity(&target)?
                    && (pending_file.is_none() || pending_file == Some(identity))
                {
                    return Err(uncertain());
                }
                // The new destination is independent of the pending publication.
                // It cannot claim the original draft or clear its reservation.
                None
            }
            State::Bound {
                target: previous,
                volume,
                file,
            } => {
                let previous = decode_target(&previous)?;
                if same_path(&previous, &target)? {
                    return Err(used_target());
                }
                if let Some(identity) = target_identity(&target)?
                    && (identity == (SaveFileIdentity { volume, file })
                        || Some(identity) == target_identity(&previous)?)
                {
                    return Err(used_target());
                }
                None
            }
            State::Unbound => {
                let before = OriginalTarget::capture(&target)?;
                let pending =
                    slot.publish(State::Pending { target: units }, Some(&current), || {
                        Ok(before.matches(&OriginalTarget::capture(&target)?))
                    })?;
                Some((before, pending))
            }
        };
        Ok(Self {
            slot,
            target,
            before,
            _target_parent: target_parent,
            _lock: lock,
        })
    }

    pub(super) fn first(&self) -> bool {
        self.before.is_some()
    }

    pub(super) fn identified_path(&self) -> &Path {
        &self.target
    }

    fn check_pending(&self, pending: &RecordImage) -> io::Result<()> {
        if RecordImage::read(&self.slot.directory.join("claim.json"))? != *pending {
            return Err(bad_record());
        }
        Ok(())
    }

    pub(super) fn finish(self, identity: SaveFileIdentity, written: &[u8]) -> io::Result<()> {
        if target_identity(&self.target)? != Some(identity) {
            return Err(uncertain());
        }
        if let Some((_, pending)) = &self.before {
            self.check_pending(pending)?;
            self.slot.publish(
                State::Bound {
                    target: encode_target(&self.target)?,
                    volume: identity.volume,
                    file: identity.file,
                },
                Some(pending),
                || {
                    let expected =
                        OriginalTarget::Present(identity, Some(Sha256::digest(written).into()));
                    Ok(expected.matches(&OriginalTarget::capture(&self.target)?))
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn abort(self) -> io::Result<()> {
        if let Some((before, pending)) = &self.before {
            self.check_pending(pending)?;
            let unchanged = || -> io::Result<bool> {
                Ok(before.matches(&OriginalTarget::capture(&self.target)?))
            };
            if !unchanged()? {
                return Err(uncertain());
            }
            self.slot
                .publish(State::Unbound, Some(pending), unchanged)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProfile(PathBuf);

    impl TestProfile {
        fn new() -> Self {
            let profile = std::env::temp_dir()
                .join(format!("texzi-shared-draft-{}", Token::random().unwrap()));
            fs::create_dir(&profile).unwrap();
            Self(profile)
        }

        fn register(&self) -> DraftId {
            let id = Token::random().unwrap();
            register(&self.0, &id).unwrap();
            id
        }

        fn claim(&self, id: &DraftId, path: &Path) -> io::Result<SaveClaim> {
            SaveClaim::acquire(&self.0, id, path)
        }
    }

    impl Drop for TestProfile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record_path(profile: &TestProfile, id: &DraftId) -> PathBuf {
        Slot::open(&profile.0, id, false)
            .unwrap()
            .directory
            .join("claim.json")
    }

    // Release the real Windows reader only after MoveFileExW has returned ERROR_ACCESS_DENIED.
    fn hold_until_denied(record: &Path, action: impl FnOnce(&Path, &Path) + 'static) {
        let reader = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(record)
            .unwrap();
        AFTER_DENIAL.with(|hook| {
            assert!(
                hook.replace(Some(Box::new(move |path, staging| {
                    drop(reader);
                    action(path, staging);
                })))
                .is_none()
            )
        });
    }

    #[test]
    fn transient_record_readers_allow_reservation_binding_and_rollback() {
        let profile = TestProfile::new();
        let id = profile.register();
        let record = record_path(&profile, &id);
        let dest = profile.0.join("saved.md");
        hold_until_denied(&record, |_, _| {});
        let claim = profile.claim(&id, &dest).unwrap();
        assert!(!dest.exists());
        hold_until_denied(&record, |_, _| {});
        claim.abort().unwrap();
        let claim = profile.claim(&id, &dest).unwrap();
        assert!(claim.first());
        fs::write(&dest, b"once").unwrap();
        let identity = target_identity(&dest).unwrap().unwrap();
        hold_until_denied(&record, |_, _| {});
        claim.finish(identity, b"once").unwrap();
        AFTER_DENIAL.with(|hook| assert!(hook.take().is_none()));
        assert_eq!(target_identity(&dest).unwrap(), Some(identity));
        assert_eq!(fs::read(&dest).unwrap(), b"once");
        let alias = profile.0.join("alias.md");
        fs::hard_link(&dest, &alias).unwrap();
        assert_eq!(
            profile.claim(&id, &alias).err().unwrap().kind(),
            ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn binding_after_two_denials_requires_a_fresh_witness() {
        for intervening_edit in [false, true] {
            let profile = TestProfile::new();
            let id = profile.register();
            let record = record_path(&profile, &id);
            let dest = profile.0.join("saved.md");
            let claim = profile.claim(&id, &dest).unwrap();
            let pending = fs::read(&record).unwrap();
            fs::write(&dest, b"once").unwrap();
            let identity = target_identity(&dest).unwrap().unwrap();
            let other = dest.clone();
            hold_until_denied(&record, move |path, stage| {
                let first = RecordImage::read(stage).unwrap();
                hold_until_denied(path, move |_, stage| {
                    assert!(RecordImage::read(stage).unwrap() == first);
                    if intervening_edit {
                        fs::write(other, b"edit").unwrap();
                    }
                });
            });
            let result = claim.finish(identity, b"once");
            AFTER_DENIAL.with(|hook| assert!(hook.take().is_none()));
            assert_eq!(target_identity(&dest).unwrap(), Some(identity));
            if intervening_edit {
                assert!(result.is_err());
                assert_eq!(fs::read(&record).unwrap(), pending);
                assert_eq!(fs::read(&dest).unwrap(), b"edit");
            } else {
                result.unwrap();
                assert_eq!(fs::read(&dest).unwrap(), b"once");
                assert_eq!(
                    profile.claim(&id, &dest).err().unwrap().kind(),
                    ErrorKind::AlreadyExists
                );
            }
        }
    }

    #[test]
    fn late_release_after_second_denial_cannot_restart_the_deadline() {
        let profile = TestProfile::new();
        let id = profile.register();
        let record = record_path(&profile, &id);
        let dest = profile.0.join("saved.md");
        let old = fs::read(&record).unwrap();
        hold_until_denied(&record, |path, _| {
            hold_until_denied(path, |_, _| std::thread::sleep(Duration::from_millis(105)));
        });
        assert_eq!(
            profile.claim(&id, &dest).err().unwrap().raw_os_error(),
            Some(5)
        );
        AFTER_DENIAL.with(|hook| assert!(hook.take().is_none()));
        assert!(!dest.exists());
        assert_eq!(fs::read(&record).unwrap(), old);
    }

    #[test]
    fn persistent_reader_leaves_old_record_and_never_removes_saved_file() {
        let profile = TestProfile::new();
        let id = profile.register();
        let record = record_path(&profile, &id);
        let dest = profile.0.join("saved.md");
        let original = fs::read(&record).unwrap();
        let hold = || {
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&record)
                .unwrap()
        };
        let reader = hold();
        assert_eq!(
            profile.claim(&id, &dest).err().unwrap().raw_os_error(),
            Some(5)
        );
        assert!(!dest.exists());
        assert_eq!(fs::read(&record).unwrap(), original);
        drop(reader);
        let claim = profile.claim(&id, &dest).unwrap();
        let pending = fs::read(&record).unwrap();
        fs::write(&dest, b"once").unwrap();
        let identity = target_identity(&dest).unwrap().unwrap();
        let reader = hold();
        assert_eq!(
            claim.finish(identity, b"once").unwrap_err().raw_os_error(),
            Some(5)
        );
        drop(reader);
        assert_eq!(fs::read(&record).unwrap(), pending);
        assert_eq!(fs::read(&dest).unwrap(), b"once");
        assert!(profile.claim(&id, &dest).is_err());
        assert!(
            !fs::read_dir(record.parent().unwrap()).unwrap().any(|e| e
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "tmp"))
        );
    }

    #[test]
    fn denied_replace_rejects_swapped_or_edited_record_and_stage() {
        for stage in [false, true] {
            for swap in [false, true] {
                let profile = TestProfile::new();
                let id = profile.register();
                let record = record_path(&profile, &id);
                let dest = profile.0.join("saved.md");
                let original = fs::read(&record).unwrap();
                hold_until_denied(&record, move |path, staging| {
                    let file = if stage { staging } else { path };
                    if swap {
                        let old = file.with_extension("old");
                        fs::rename(file, &old).unwrap();
                        fs::copy(old, file).unwrap();
                    } else {
                        fs::write(file, b"changed").unwrap();
                    }
                });
                assert!(profile.claim(&id, &dest).is_err());
                AFTER_DENIAL.with(|hook| assert!(hook.take().is_none()));
                assert!(!dest.exists());
                if stage || swap {
                    assert_eq!(fs::read(&record).unwrap(), original);
                } else {
                    assert_eq!(fs::read(&record).unwrap(), b"changed");
                }
                if stage {
                    assert!(
                        fs::read_dir(record.parent().unwrap()).unwrap().any(|e| e
                            .unwrap()
                            .path()
                            .extension()
                            .is_some_and(|e| e == "tmp"))
                    );
                }
            }
        }
    }

    #[test]
    fn denial_does_not_authorize_a_changed_destination() {
        for step in 0..3 {
            let profile = TestProfile::new();
            let id = profile.register();
            let record = record_path(&profile, &id);
            let dest = profile.0.join("saved.md");
            let claim = (step != 0).then(|| profile.claim(&id, &dest).unwrap());
            let old = fs::read(&record).unwrap();
            if step == 2 {
                fs::write(&dest, b"once").unwrap();
            }
            let other = dest.clone();
            hold_until_denied(&record, move |_, _| fs::write(other, b"edit").unwrap());
            match step {
                0 => assert!(profile.claim(&id, &dest).is_err()),
                1 => assert!(claim.unwrap().abort().is_err()),
                _ => assert!(
                    claim
                        .unwrap()
                        .finish(target_identity(&dest).unwrap().unwrap(), b"once")
                        .is_err()
                ),
            }
            assert_eq!(fs::read(&record).unwrap(), old);
            assert_eq!(fs::read(&dest).unwrap(), b"edit");
        }
    }

    #[test]
    fn protected_copy_matches_canonical_parent_and_windows_ordinal_leaf() {
        let profile = TestProfile::new();
        let original = profile.0.canonicalize().unwrap().join("draft-ä.md");
        let picked = profile.0.join("DRAFT-Ä.MD");
        assert!(protected_copy_target(Some(&original), &picked).is_err());
        assert!(protected_copy_target(Some(&original), Path::new("relative.md")).is_err());
        assert!(protected_copy_target(Some(&original), &profile.0.join("draft-ä.md.")).is_err());
        let other = profile.0.join("other");
        fs::create_dir(&other).unwrap();
        let dest = other.join("DRAFT-Ä.MD");
        let (resolved, _pin) = protected_copy_target(Some(&original), &dest).unwrap();
        assert_eq!(resolved, other.canonicalize().unwrap().join("DRAFT-Ä.MD"));
        assert!(!resolved.try_exists().unwrap());
    }

    #[test]
    fn first_save_blocks_path_case_and_file_aliases_but_allows_a_distinct_destination() {
        let profile = TestProfile::new();
        let id = profile.register();
        let first = profile.0.join("draft-ä.md");
        let claim = profile.claim(&id, &first).unwrap();
        assert!(claim.first());
        fs::write(claim.identified_path(), b"the saved draft").unwrap();
        let written = target_identity(claim.identified_path()).unwrap().unwrap();
        claim.finish(written, b"the saved draft").unwrap();
        validate(&profile.0, &id).unwrap();

        let alias = profile.0.join("hard-link.md");
        fs::hard_link(&first, &alias).unwrap();
        for blocked in [&first, &first.with_file_name("DRAFT-Ä.MD"), &alias] {
            assert_eq!(
                profile.claim(&id, blocked).err().unwrap().kind(),
                ErrorKind::AlreadyExists
            );
        }

        // A later ordinary replacement changes the file ID at the claimed path.
        fs::remove_file(&first).unwrap();
        fs::write(&first, b"the later save").unwrap();
        assert_ne!(target_identity(&first).unwrap(), Some(written));
        let new_alias = profile.0.join("current-hard-link.md");
        fs::hard_link(&first, &new_alias).unwrap();
        assert_eq!(
            profile.claim(&id, &new_alias).err().unwrap().kind(),
            ErrorKind::AlreadyExists
        );

        let distinct = profile.0.join("distinct.md");
        fs::write(&distinct, b"the later save").unwrap();
        let claim = profile.claim(&id, &distinct).unwrap();
        assert!(!claim.first());
        let identity = target_identity(claim.identified_path()).unwrap().unwrap();
        claim.finish(identity, b"the later save").unwrap();
        assert_eq!(fs::read(first).unwrap(), b"the later save");
        assert_eq!(fs::read(alias).unwrap(), b"the saved draft");
    }

    #[test]
    fn first_reservation_is_exclusive_and_unchanged_failures_can_retry() {
        let profile = TestProfile::new();
        let id = profile.register();
        let original = profile.0.join("draft.md");
        let distinct = profile.0.join("elsewhere.md");
        let claim = profile.claim(&id, &original).unwrap();
        assert_eq!(
            profile.claim(&id, &distinct).err().unwrap().kind(),
            ErrorKind::WouldBlock
        );
        claim.abort().unwrap();

        fs::write(&original, b"existing file").unwrap();
        let claim = profile.claim(&id, &original).unwrap();
        claim.abort().unwrap();
        assert_eq!(fs::read(original).unwrap(), b"existing file");
        let claim = profile.claim(&id, &distinct).unwrap();
        assert!(claim.first());
        claim.abort().unwrap();
    }

    #[test]
    fn changed_or_abandoned_reservation_keeps_outcome_pending() {
        let profile = TestProfile::new();
        let original = profile.0.join("draft.md");
        let distinct = profile.0.join("elsewhere.md");
        let abandoned = profile.register();
        drop(profile.claim(&abandoned, &original).unwrap());
        validate(&profile.0, &abandoned).unwrap();
        assert!(profile.claim(&abandoned, &original).is_err());
        let alternative = profile.claim(&abandoned, &distinct).unwrap();
        assert!(!alternative.first());
        alternative.abort().unwrap();
        assert!(profile.claim(&abandoned, &original).is_err());
        // With no current file at the first location, a pre-existing destination
        // might be the published file under a new name.
        fs::write(&distinct, b"an existing file").unwrap();
        assert!(profile.claim(&abandoned, &distinct).is_err());

        let changed = profile.register();
        fs::write(&original, b"before").unwrap();
        let identity = target_identity(&original).unwrap();
        let claim = profile.claim(&changed, &original).unwrap();
        fs::write(&original, b"after!").unwrap();
        assert_eq!(target_identity(&original).unwrap(), identity);
        assert!(claim.abort().is_err());
        assert!(profile.claim(&changed, &original).is_err());
        let alias = profile.0.join("hard-link.md");
        fs::hard_link(&original, &alias).unwrap();
        assert!(profile.claim(&changed, &alias).is_err());
        let alternative = profile.claim(&changed, &distinct).unwrap();
        assert!(!alternative.first());
        alternative.abort().unwrap();
        assert_eq!(fs::read(original).unwrap(), b"after!");
    }

    #[test]
    fn missing_corrupt_or_mismatched_state_cannot_recreate_a_draft() {
        let profile = TestProfile::new();
        let id = profile.register();
        let target = profile.0.join("draft.md");
        assert!(register(&profile.0, &id).is_err());
        let traversal: DraftId = serde_json::from_str(r#""..\\outside""#).unwrap();
        assert!(register(&profile.0, &traversal).is_err());
        assert!(validate(&profile.0, &traversal).is_err());
        assert!(profile.claim(&traversal, &target).is_err());
        assert!(!profile.0.join("texzi").join("outside").exists());

        let record = profile
            .0
            .join("texzi")
            .join(ROOT)
            .join(id.as_str())
            .join("claim.json");
        fs::remove_file(&record).unwrap();
        assert!(validate(&profile.0, &id).is_err());
        assert!(profile.claim(&id, &target).is_err());
        fs::write(&record, b"not a record").unwrap();
        assert!(profile.claim(&id, &target).is_err());

        let other = profile.register();
        let wrong_draft = profile
            .0
            .join("texzi")
            .join(ROOT)
            .join(other.as_str())
            .join("claim.json");
        fs::copy(wrong_draft, record).unwrap();
        assert!(profile.claim(&id, &target).is_err());
        assert!(!target.exists());
    }
}
