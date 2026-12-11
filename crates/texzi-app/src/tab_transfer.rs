//! A local, one-shot offer between two Texzi workbench processes.
//!
//! Only the originating process makes the final decision. The receiver first
//! mounts a read-only copy and then acknowledges the exact offer. A failed or
//! missing acknowledgement leaves the originating editor as the owner.

use std::{
    env, fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, MoveFileExW,
    },
};

pub(crate) const FLAG: &str = "--texzi-tab-transfer=";
const MAX_WIRE: u64 = 96 * 1024 * 1024;
const CONTROL_LIMIT: u64 = 1024;
const NEW_OFFER_LIFETIME: Duration = Duration::from_secs(60);
// Settings offers bind a verified workspace separately from the UI state.
// An older receiver cannot acknowledge a draft without preserving its scope.
const PROTOCOL: u8 = 3;
const REQUEST: &str = "offer.json";
const CLAIMED: &str = "claim";
const ACK: &str = "ack.json";
const DECISION: &str = "decision.json";
const ACCEPTED: &str = "accepted.json";
const RELEASED: &str = "released.json";
const COMPLETED: &str = "completed.json";
const FINAL: &str = "final.json";
const MARKERS: [&str; 6] = [ACK, DECISION, ACCEPTED, RELEASED, COMPLETED, FINAL];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Token(String);

impl Token {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        (value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
        .then(|| Self(value.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn random() -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        // SAFETY: BCrypt receives a writable 32 byte buffer for the duration of
        // the call. A null handle with this flag selects the Windows system RNG.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return Err(io::Error::other(format!(
                "BCryptGenRandom failed: {status:#x}"
            )));
        }
        Ok(Self(
            bytes.into_iter().map(|b| format!("{b:02x}")).collect(),
        ))
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Decision {
    Pending,
    Commit,
    Abort,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    protocol: u8,
    token: Token,
    payload: T,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    token: Token,
    fingerprint: [u8; 32],
    decision: Decision,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn ordinary(meta: &Metadata) -> bool {
    // Windows directory junctions have REPARSE_POINT even when std does not
    // classify them as symbolic links.
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

fn checked_directory(path: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !ordinary(&metadata) {
        return Err(invalid("transfer directory is not a plain directory"));
    }
    path.canonicalize()
}

fn child_directory(parent: &Path, name: &str, create: bool, unique: bool) -> io::Result<PathBuf> {
    let candidate = parent.join(name);
    if create {
        match fs::create_dir(&candidate) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists && !unique => {}
            Err(error) => return Err(error),
        }
    }
    let exact = checked_directory(&candidate)?;
    if exact.parent() != Some(parent) || !exact.file_name().is_some_and(|leaf| leaf == name) {
        return Err(invalid("transfer directory is outside the current profile"));
    }
    Ok(exact)
}

fn profile_root() -> io::Result<PathBuf> {
    let local = PathBuf::from(
        env::var_os("LOCALAPPDATA").ok_or_else(|| invalid("current local profile unavailable"))?,
    );
    if !local.is_absolute() {
        return Err(invalid("current local profile is not absolute"));
    }
    let local = checked_directory(&local)?;
    let texzi = child_directory(&local, "texzi", true, false)?;
    child_directory(&texzi, "tab-transfer-v1", true, false)
}

fn new_file(directory: &Path, name: &str) -> io::Result<File> {
    if checked_directory(directory)? != directory {
        return Err(invalid("transfer directory changed"));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.join(name))
}

fn open_file(directory: &Path, name: &str) -> io::Result<File> {
    if checked_directory(directory)? != directory {
        return Err(invalid("transfer directory changed"));
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.join(name))?;
    let meta = file.metadata()?;
    if !meta.is_file() || !ordinary(&meta) {
        return Err(invalid("transfer entry is not an ordinary file"));
    }
    Ok(file)
}

fn bounded_read(directory: &Path, name: &str, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_file(directory, name)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("transfer exceeds its byte budget"));
    }
    Ok(bytes)
}

fn publish(from: &Path, to: &Path) -> io::Result<()> {
    let from: Vec<u16> = from.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both vectors are valid, null-terminated Windows paths held for
    // the call. Flags zero forbids an overwrite or cross-volume copy.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn staged_marker(name: &str) -> String {
    format!("{name}.tmp")
}

fn remove_entry(directory: &Path, name: &str) -> io::Result<()> {
    let path = directory.join(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && ordinary(&meta) => fs::remove_file(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(invalid("could not reclaim unexpected transfer entry")),
        Err(error) => Err(error),
    }
}

struct OfferWriter {
    file: io::BufWriter<File>,
    written: u64,
    digest: Sha256,
}

impl Write for OfferWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.written.saturating_add(bytes.len() as u64) > MAX_WIRE {
            return Err(invalid("transfer exceeds its byte budget"));
        }
        let count = self.file.write(bytes)?;
        self.written += count as u64;
        self.digest.update(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn write_offer<T: Serialize>(directory: &Path, token: &Token, payload: &T) -> io::Result<[u8; 32]> {
    let mut writer = OfferWriter {
        file: io::BufWriter::new(new_file(directory, REQUEST)?),
        written: 0,
        digest: Sha256::new(),
    };
    serde_json::to_writer(
        &mut writer,
        &Envelope {
            protocol: PROTOCOL,
            token: token.clone(),
            payload,
        },
    )?;
    writer.flush()?;
    writer.file.get_ref().sync_all()?;
    Ok(writer.digest.finalize().into())
}

struct Exchange {
    directory: PathBuf,
    token: Token,
    fingerprint: [u8; 32],
}

impl Exchange {
    fn read_marker(&self, name: &str) -> io::Result<Option<Decision>> {
        let bytes = match bounded_read(&self.directory, name, CONTROL_LIMIT) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let marker: Marker = serde_json::from_slice(&bytes)?;
        if marker.token != self.token || marker.fingerprint != self.fingerprint {
            return Err(invalid("transfer acknowledgement belongs to another offer"));
        }
        Ok(Some(marker.decision))
    }

    fn mark(&self, name: &str, decision: Decision) -> io::Result<()> {
        let marker = Marker {
            token: self.token.clone(),
            fingerprint: self.fingerprint,
            decision,
        };
        let bytes = serde_json::to_vec(&marker)?;
        let staging = staged_marker(name);
        let mut writer = new_file(&self.directory, &staging)?;
        let written = writer.write_all(&bytes).and_then(|()| writer.sync_all());
        drop(writer);
        let result = written
            .and_then(|()| publish(&self.directory.join(&staging), &self.directory.join(name)));
        if result.is_err() {
            let _ = remove_entry(&self.directory, &staging);
        }
        result
    }

    fn decision(&self) -> io::Result<Decision> {
        let initial = self.read_marker(DECISION)?.unwrap_or(Decision::Pending);
        if initial == Decision::Commit {
            if self.read_marker(RELEASED)? == Some(Decision::Abort)
                || self.read_marker(FINAL)? == Some(Decision::Abort)
            {
                return Ok(Decision::Abort);
            }
        }
        Ok(initial)
    }

    fn accepted(&self) -> io::Result<bool> {
        Ok(self.read_marker(ACCEPTED)? == Some(Decision::Commit))
    }

    fn released(&self) -> io::Result<bool> {
        Ok(self.read_marker(RELEASED)? == Some(Decision::Commit))
    }

    fn completed(&self) -> io::Result<bool> {
        Ok(self.read_marker(COMPLETED)? == Some(Decision::Commit))
    }

    fn completion_acknowledged(&self) -> io::Result<bool> {
        Ok(self.read_marker(FINAL)? == Some(Decision::Commit))
    }

    fn reclaim(&self) -> io::Result<()> {
        if checked_directory(&self.directory)? != self.directory {
            return Err(invalid("transfer directory changed"));
        }
        // Keep the claim in place through the last control-file removal.
        for name in MARKERS {
            remove_entry(&self.directory, &staged_marker(name))?;
            remove_entry(&self.directory, name)?;
        }
        remove_entry(&self.directory, REQUEST)?;
        remove_entry(&self.directory, CLAIMED)?;
        fs::remove_dir(&self.directory)
    }
}

pub(crate) struct Offer(Exchange, AtomicBool);

impl Offer {
    pub(crate) fn create<T: Serialize>(payload: &T) -> io::Result<Self> {
        Self::create_in(&profile_root()?, payload)
    }

    fn create_in<T: Serialize>(root: &Path, payload: &T) -> io::Result<Self> {
        let token = Token::random()?;
        let directory = child_directory(root, token.as_str(), true, true)?;
        let fingerprint = match write_offer(&directory, &token, payload) {
            Ok(hash) => hash,
            Err(error) => {
                let _ = fs::remove_file(directory.join(REQUEST));
                let _ = fs::remove_dir(directory);
                return Err(error);
            }
        };
        Ok(Self(
            Exchange {
                token,
                directory,
                fingerprint,
            },
            AtomicBool::new(false),
        ))
    }

    pub(crate) fn token(&self) -> &Token {
        &self.0.token
    }

    pub(crate) fn acknowledged(&self) -> io::Result<bool> {
        Ok(self.0.read_marker(ACK)? == Some(Decision::Commit))
    }

    pub(crate) fn commit(&self) -> io::Result<()> {
        if !self.acknowledged()? {
            return Err(invalid("destination has not mounted the offered tab"));
        }
        self.0.mark(DECISION, Decision::Commit)
    }

    pub(crate) fn abort(&self) -> io::Result<()> {
        let initial = self.0.decision()?;
        match initial {
            Decision::Pending => self.0.mark(DECISION, Decision::Abort)?,
            Decision::Commit if self.0.released()? => {
                self.0.mark(FINAL, Decision::Abort)?;
            }
            Decision::Commit => self.0.mark(RELEASED, Decision::Abort)?,
            Decision::Abort => {}
        }
        self.1.store(true, Ordering::Release);
        if initial != Decision::Pending {
            return Ok(());
        }
        // Creating the same exclusive claim marker as the receiver lets an
        // unclaimed offer be reclaimed without racing a receiver's mount.
        match new_file(&self.0.directory, CLAIMED) {
            Ok(file) => {
                drop(file);
                self.0.reclaim()
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn accepted(&self) -> io::Result<bool> {
        self.0.accepted()
    }

    pub(crate) fn release(&self) -> io::Result<()> {
        if self.0.decision()? != Decision::Commit || !self.accepted()? {
            return Err(invalid("destination has not accepted the tab"));
        }
        self.0.mark(RELEASED, Decision::Commit)
    }

    pub(crate) fn completed(&self) -> io::Result<bool> {
        self.0.completed()
    }

    pub(crate) fn acknowledge_completion(&self) -> io::Result<()> {
        if self.0.decision()? != Decision::Commit || !self.0.completed()? {
            return Err(invalid("destination has not durably received the tab"));
        }
        self.0.mark(FINAL, Decision::Commit)?;
        self.1.store(true, Ordering::Release);
        Ok(())
    }

    /// The process owner may call this after its exact launched child exits.
    pub(crate) fn reclaim_after_receiver_exit(&self) -> io::Result<()> {
        match self.0.reclaim() {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        if !self.1.load(Ordering::Acquire) {
            let _ = self.abort();
        }
    }
}

pub(crate) struct Claim<T> {
    exchange: Exchange,
    payload: T,
}

impl<T: DeserializeOwned> Claim<T> {
    pub(crate) fn open(token: Token) -> io::Result<Self> {
        Self::open_in(&profile_root()?, token)
    }

    fn open_in(root: &Path, token: Token) -> io::Result<Self> {
        if Token::parse(token.as_str()).is_none() {
            return Err(invalid("transfer token is malformed"));
        }
        let directory = child_directory(root, token.as_str(), false, false)?;
        let age = open_file(&directory, REQUEST)?
            .metadata()?
            .modified()?
            .elapsed();
        if age.map_or(true, |elapsed| elapsed > NEW_OFFER_LIFETIME) {
            return Err(invalid("transfer offer has expired"));
        }
        new_file(&directory, CLAIMED)?;
        let claim = Self::read_claim(&directory, token);
        if claim.is_err() {
            let _ = remove_entry(&directory, CLAIMED);
        }
        claim
    }

    fn read_claim(directory: &Path, token: Token) -> io::Result<Self> {
        let bytes = bounded_read(directory, REQUEST, MAX_WIRE)?;
        let envelope: Envelope<T> = serde_json::from_slice(&bytes)?;
        if envelope.protocol != PROTOCOL || envelope.token != token {
            return Err(invalid("transfer token or protocol does not match"));
        }
        let exchange = Exchange {
            fingerprint: Sha256::digest(&bytes).into(),
            directory: directory.to_path_buf(),
            token,
        };
        if exchange.decision()? != Decision::Pending {
            return Err(invalid("transfer offer has already ended"));
        }
        Ok(Self {
            exchange,
            payload: envelope.payload,
        })
    }

    pub(crate) fn payload(&self) -> &T {
        &self.payload
    }

    pub(crate) fn acknowledge(&self) -> io::Result<()> {
        if self.decision()? != Decision::Pending {
            return Err(invalid("transfer offer has already ended"));
        }
        self.exchange.mark(ACK, Decision::Commit)
    }

    pub(crate) fn decision(&self) -> io::Result<Decision> {
        self.exchange.decision()
    }

    pub(crate) fn accept(&self) -> io::Result<()> {
        if self.decision()? != Decision::Commit {
            return Err(invalid("source has not committed the transfer"));
        }
        self.exchange.mark(ACCEPTED, Decision::Commit)
    }

    pub(crate) fn released(&self) -> io::Result<bool> {
        self.exchange.released()
    }

    /// Record the destination's durable ownership after it has written its
    /// recovery state. The receiving editor can remain frozen until the
    /// origin observes and acknowledges this receipt.
    pub(crate) fn complete(&self) -> io::Result<()> {
        if self.decision()? != Decision::Commit || !self.released()? {
            return Err(invalid("source has not authorized durable recovery"));
        }
        self.exchange.mark(COMPLETED, Decision::Commit)
    }

    pub(crate) fn completion_acknowledged(&self) -> io::Result<bool> {
        self.exchange.completion_acknowledged()
    }

    /// Only the receiver reclaims a completed exchange. A pending offer still
    /// belongs to its originating window.
    pub(crate) fn finish(self) -> io::Result<()> {
        if self.decision()? != Decision::Abort && !self.completion_acknowledged()? {
            return Err(invalid("cannot remove a pending transfer"));
        }
        self.exchange.reclaim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Tab {
        text: String,
        caret: (usize, usize),
        scroll: (f32, f32),
    }

    fn directory() -> PathBuf {
        let parent = env::temp_dir().canonicalize().unwrap();
        child_directory(&parent, Token::random().unwrap().as_str(), true, true).unwrap()
    }

    #[test]
    fn token_is_a_fixed_identifier_not_a_path() {
        assert!(Token::parse("../offer.json").is_none());
        assert!(Token::parse(&"A".repeat(64)).is_none());
        assert!(Token::parse(&"a".repeat(65)).is_none());
        assert_eq!(
            Token::parse(&"3".repeat(64)).unwrap().as_str(),
            "3".repeat(64)
        );
    }

    #[test]
    fn acknowledgement_requires_the_unique_mounted_offer() {
        let root = directory();
        let draft = Tab {
            text: "尚未保存\n".into(),
            caret: (3, 4),
            scroll: (0.0, 320.0),
        };
        let origin = Offer::create_in(&root, &draft).unwrap();
        assert!(!origin.acknowledged().unwrap());
        assert!(origin.commit().is_err());
        let receiver = Claim::<Tab>::open_in(&root, origin.token().clone()).unwrap();
        assert_eq!(receiver.payload(), &draft);
        assert!(Claim::<Tab>::open_in(&root, origin.token().clone()).is_err());
        assert_eq!(receiver.decision().unwrap(), Decision::Pending);
        receiver.acknowledge().unwrap();
        assert!(origin.acknowledged().unwrap());
        origin.commit().unwrap();
        assert_eq!(receiver.decision().unwrap(), Decision::Commit);
        assert!(origin.release().is_err());
        receiver.accept().unwrap();
        assert!(origin.accepted().unwrap());
        assert!(!receiver.released().unwrap());
        origin.release().unwrap();
        assert!(receiver.released().unwrap());
        assert!(!origin.completed().unwrap());
        assert!(origin.acknowledge_completion().is_err());
        receiver.complete().unwrap();
        assert!(origin.completed().unwrap());
        assert!(!receiver.completion_acknowledged().unwrap());
        origin.acknowledge_completion().unwrap();
        assert!(receiver.completion_acknowledged().unwrap());
        receiver.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn the_previous_wire_version_cannot_claim_or_acknowledge_an_offer() {
        let root = directory();
        let offer = Offer::create_in(&root, &17u64).unwrap();
        let directory = root.join(offer.token().as_str());
        let mut old: Envelope<u64> =
            serde_json::from_slice(&fs::read(directory.join(REQUEST)).unwrap()).unwrap();
        old.protocol = 2;
        fs::write(directory.join(REQUEST), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(Claim::<u64>::open_in(&root, offer.token().clone()).is_err());
        assert!(!directory.join(CLAIMED).exists());
        assert!(!directory.join(ACK).exists());
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn relinquished_or_dead_receiver_cannot_keep_sensitive_temporary_content() {
        let root = directory();
        let unclaimed = Offer::create_in(&root, &17u64).unwrap();
        let token = unclaimed.token().clone();
        unclaimed.abort().unwrap();
        assert!(Claim::<u64>::open_in(&root, token.clone()).is_err());
        assert!(!root.join(token.as_str()).exists());
        let claimed = Offer::create_in(&root, &19u64).unwrap();
        let receiver = Claim::<u64>::open_in(&root, claimed.token().clone()).unwrap();
        drop(receiver);
        claimed.reclaim_after_receiver_exit().unwrap();
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn fixed_commit_cannot_be_overwritten_by_concurrent_abort() {
        let root = directory();
        let offer = Offer::create_in(&root, &21u64).unwrap();
        let receiver = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        receiver.acknowledge().unwrap();
        std::thread::scope(|scope| {
            let commit = scope.spawn(|| offer.commit());
            let abort = scope.spawn(|| offer.abort());
            let commit = commit.join().unwrap();
            let abort = abort.join().unwrap();
            assert!(commit.is_ok() || abort.is_ok());
            assert_eq!(
                receiver.decision().unwrap(),
                if abort.is_ok() {
                    Decision::Abort
                } else {
                    Decision::Commit
                },
            );
        });
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn abort_and_final_receipt_cannot_both_finish_the_durable_receiver() {
        let root = directory();
        let offer = Offer::create_in(&root, &23u64).unwrap();
        let receiver = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        receiver.acknowledge().unwrap();
        offer.commit().unwrap();
        receiver.accept().unwrap();
        offer.release().unwrap();
        receiver.complete().unwrap();
        std::thread::scope(|scope| {
            let complete = scope.spawn(|| offer.acknowledge_completion());
            let abort = scope.spawn(|| offer.abort());
            let complete = complete.join().unwrap();
            let abort = abort.join().unwrap();
            assert_ne!(complete.is_ok(), abort.is_ok());
            assert_eq!(
                receiver.completion_acknowledged().unwrap(),
                complete.is_ok()
            );
            assert_eq!(
                receiver.decision().unwrap(),
                if complete.is_ok() {
                    Decision::Commit
                } else {
                    Decision::Abort
                },
            );
        });
        receiver.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn receiver_can_observe_abort_after_initial_commit() {
        let root = directory();
        let offer = Offer::create_in(&root, &31u64).unwrap();
        let receiver = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        receiver.acknowledge().unwrap();
        offer.commit().unwrap();
        receiver.accept().unwrap();
        offer.abort().unwrap();
        assert_eq!(receiver.decision().unwrap(), Decision::Abort);
        assert!(offer.release().is_err());
        assert!(receiver.complete().is_err());
        receiver.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn abort_keeps_a_claim_from_reporting_completed() {
        let root = directory();
        let offer = Offer::create_in(&root, &17u64).unwrap();
        let claim = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        offer.abort().unwrap();
        assert!(claim.acknowledge().is_err());
        assert!(offer.commit().is_err());
        assert_eq!(claim.decision().unwrap(), Decision::Abort);
        claim.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }
}
