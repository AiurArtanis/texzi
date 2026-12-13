//! A local, one-shot offer between two Texzi workbench processes.
//!
//! Only the origin can commit ownership. After durable receipt, a timed-out
//! receiver competes for the same write-once final marker with an abort.
//! It must not discard the received document unless that abort is certain.

use crate::editor_owner::{MAX_RECOVERY_TEXT_BYTES, check_recovery_text_size};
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
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, MoveFileExW,
    },
};

pub(crate) const FLAG: &str = "--texzi-tab-transfer=";
const MAX_METADATA: u64 = 96 * 1024 * 1024;
const CONTROL_LIMIT: u64 = 1024;
const NEW_OFFER_LIFETIME: Duration = Duration::from_secs(60);
// Version 5 stores UTF-8 document text apart from its JSON metadata.
const FRAME_MAGIC: &[u8; 8] = b"TEXZITF\x05";
const FRAME_HEADER_BYTES: usize = FRAME_MAGIC.len() + 2 * size_of::<u64>();
// Keep the existing leaf so old exchanges still use the same cleanup rules.
const REQUEST: &str = "offer.json";
const CLAIMED: &str = "claim";
const ACK: &str = "ack.json";
const DECISION: &str = "decision.json";
const ACCEPTED: &str = "accepted.json";
const RELEASED: &str = "released.json";
const COMPLETED: &str = "completed.json";
const FINAL: &str = "final.json";
const ABORT_STAGING: &str = "final.abort.tmp";
const ORIGIN_ABORT_STAGING: &str = "final.origin-abort.tmp";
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

    pub(crate) fn random() -> io::Result<Self> {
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

fn open_file(directory: &Path, name: &str, share: u32) -> io::Result<File> {
    if checked_directory(directory)? != directory {
        return Err(invalid("transfer directory changed"));
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.join(name))?;
    let meta = file.metadata()?;
    if !meta.is_file() || !ordinary(&meta) {
        return Err(invalid("transfer entry is not an ordinary file"));
    }
    Ok(file)
}

fn read_marker_bytes(directory: &Path, name: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    // MoveFileExW can expose the final name before closing its DELETE
    // handle. Only immutable published receipts may overlap that handle.
    debug_assert!(MARKERS.contains(&name));
    open_file(directory, name, FILE_SHARE_READ | FILE_SHARE_DELETE)?
        .take(CONTROL_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CONTROL_LIMIT {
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

#[derive(Default)]
struct MetadataBuffer(Vec<u8>);

impl Write for MetadataBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > MAX_METADATA.saturating_sub(self.0.len() as u64) {
            return Err(invalid("transfer metadata exceeds its byte budget"));
        }
        self.0.try_reserve(bytes.len()).map_err(io::Error::other)?;
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_frame<T: Serialize>(
    writer: &mut impl Write,
    token: &Token,
    payload: &T,
    body: &str,
) -> io::Result<[u8; 32]> {
    check_recovery_text_size(body)
        .map_err(|_| invalid("transfer document exceeds its recovery byte budget"))?;
    let body = body.as_bytes();
    let mut metadata = MetadataBuffer::default();
    serde_json::to_writer(
        &mut metadata,
        &Envelope {
            token: token.clone(),
            payload,
        },
    )?;
    let mut header = [0u8; FRAME_HEADER_BYTES];
    let (magic, lengths) = header.split_at_mut(FRAME_MAGIC.len());
    let (metadata_len, body_len) = lengths.split_at_mut(size_of::<u64>());
    magic.copy_from_slice(FRAME_MAGIC);
    metadata_len.copy_from_slice(&(metadata.0.len() as u64).to_le_bytes());
    body_len.copy_from_slice(&(body.len() as u64).to_le_bytes());

    let mut digest = Sha256::new();
    for chunk in [header.as_slice(), metadata.0.as_slice(), body] {
        writer.write_all(chunk)?;
        digest.update(chunk);
    }
    Ok(digest.finalize().into())
}

fn read_exact_bytes(reader: &mut impl Read, len: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(io::Error::other)?;
    bytes.resize(len, 0);
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_frame<T: DeserializeOwned>(
    reader: &mut impl Read,
    file_len: u64,
    token: &Token,
) -> io::Result<(T, String, [u8; 32])> {
    let mut header = [0u8; FRAME_HEADER_BYTES];
    reader.read_exact(&mut header)?;
    let (magic, lengths) = header.split_at(FRAME_MAGIC.len());
    if magic != FRAME_MAGIC {
        return Err(invalid("transfer protocol does not match"));
    }
    let (metadata_len, body_len) = lengths.split_at(size_of::<u64>());
    let metadata_len = u64::from_le_bytes(metadata_len.try_into().unwrap());
    let body_len = u64::from_le_bytes(body_len.try_into().unwrap());
    let frame_len = (FRAME_HEADER_BYTES as u64)
        .checked_add(metadata_len)
        .and_then(|len| len.checked_add(body_len));
    if metadata_len > MAX_METADATA
        || body_len > MAX_RECOVERY_TEXT_BYTES
        || frame_len != Some(file_len)
    {
        return Err(invalid("transfer frame length is invalid"));
    }
    let metadata_len =
        usize::try_from(metadata_len).map_err(|_| invalid("transfer metadata is too large"))?;
    let body_len =
        usize::try_from(body_len).map_err(|_| invalid("transfer document is too large"))?;

    let mut digest = Sha256::new();
    digest.update(header);
    let metadata = read_exact_bytes(reader, metadata_len)?;
    digest.update(&metadata);
    let Envelope {
        token: offered,
        payload,
    } = serde_json::from_slice(&metadata)?;
    if &offered != token {
        return Err(invalid("transfer token does not match"));
    }
    drop(metadata);
    let body = String::from_utf8(read_exact_bytes(reader, body_len)?)
        .map_err(|_| invalid("transfer document is not UTF-8"))?;
    if reader.read(&mut [0u8; 1])? != 0 {
        return Err(invalid("transfer frame has trailing bytes"));
    }
    check_recovery_text_size(&body)
        .map_err(|_| invalid("transfer document exceeds its recovery byte budget"))?;
    digest.update(body.as_bytes());
    Ok((payload, body, digest.finalize().into()))
}

fn write_offer<T: Serialize>(
    directory: &Path,
    token: &Token,
    payload: &T,
    body: &str,
) -> io::Result<[u8; 32]> {
    let mut writer = io::BufWriter::new(new_file(directory, REQUEST)?);
    let fingerprint = write_frame(&mut writer, token, payload, body)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(fingerprint)
}

#[cfg(test)]
thread_local! {
    static COMMIT_STAGED: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const {std::cell::Cell::new(None)};
}

struct Exchange {
    directory: PathBuf,
    token: Token,
    fingerprint: [u8; 32],
}

// Preserve the original io::Error (notably raw_os_error) for the protocol.
// Test logs identify the operation without recording the profile or token.
fn marker_io<T>(_operation: &str, _name: &str, result: io::Result<T>) -> io::Result<T> {
    #[cfg(test)]
    if let Err(error) = &result {
        eprintln!("handoff {_operation} {_name}: {error:?}");
    }
    result
}

impl Exchange {
    fn read_marker(&self, name: &str) -> io::Result<Option<Decision>> {
        let bytes = match read_marker_bytes(&self.directory, name) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return marker_io("read", name, Err(error)),
        };
        let marker: Marker = serde_json::from_slice(&bytes)?;
        if marker.token != self.token || marker.fingerprint != self.fingerprint {
            return Err(invalid("transfer acknowledgement belongs to another offer"));
        }
        Ok(Some(marker.decision))
    }

    fn mark(&self, name: &str, decision: Decision) -> io::Result<()> {
        self.mark_via(name, decision, staged_marker(name))
    }

    fn mark_via(&self, name: &str, decision: Decision, staging: String) -> io::Result<()> {
        let marker = Marker {
            token: self.token.clone(),
            fingerprint: self.fingerprint,
            decision,
        };
        let bytes = serde_json::to_vec(&marker)?;
        let mut writer = marker_io("create", &staging, new_file(&self.directory, &staging))?;
        let written = marker_io(
            "write/sync",
            &staging,
            writer.write_all(&bytes).and_then(|()| writer.sync_all()),
        );
        drop(writer);
        #[cfg(test)]
        if name == FINAL
            && decision == Decision::Commit
            && written.is_ok()
            && let Some(run) = COMMIT_STAGED.take()
        {
            run();
        }
        let result = written.and_then(|()| {
            marker_io(
                "publish",
                name,
                publish(&self.directory.join(&staging), &self.directory.join(name)),
            )
        });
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

    // A failed move alone says nothing about which side owns the handoff.
    // Re-read the exact token and payload digest before accepting a winner.
    fn publish_final(&self, decision: Decision, staging: String) -> io::Result<Decision> {
        match self.mark_via(FINAL, decision, staging) {
            Ok(()) => Ok(decision),
            Err(error) => match self.read_marker(FINAL)? {
                Some(winner @ (Decision::Commit | Decision::Abort)) => Ok(winner),
                _ => Err(error),
            },
        }
    }

    fn completion_acknowledged(&self) -> io::Result<bool> {
        Ok(self.read_marker(FINAL)? == Some(Decision::Commit))
    }

    fn reclaim(&self) -> io::Result<()> {
        if checked_directory(&self.directory)? != self.directory {
            return Err(invalid("transfer directory changed"));
        }
        // Keep the claim in place through the last control-file removal.
        remove_entry(&self.directory, ABORT_STAGING)?;
        remove_entry(&self.directory, ORIGIN_ABORT_STAGING)?;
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
    pub(crate) fn create<T: Serialize>(payload: &T, body: &str) -> io::Result<Self> {
        Self::create_in(&profile_root()?, payload, body)
    }

    fn create_in<T: Serialize>(root: &Path, payload: &T, body: &str) -> io::Result<Self> {
        let token = Token::random()?;
        let directory = child_directory(root, token.as_str(), true, true)?;
        let fingerprint = match write_offer(&directory, &token, payload, body) {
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
                if self
                    .0
                    .publish_final(Decision::Abort, ORIGIN_ABORT_STAGING.into())?
                    != Decision::Abort
                {
                    return Err(invalid("transfer already committed"));
                }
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
        if self
            .0
            .publish_final(Decision::Commit, staged_marker(FINAL))?
            != Decision::Commit
        {
            return Err(invalid("receiver cancelled the transfer"));
        }
        self.1.store(true, Ordering::Release);
        Ok(())
    }

    // The origin has already verified COMPLETED and tried Commit. If the
    // result is unclear, only cancel or read back a bound winner from now on.
    pub(crate) fn cancel_or_read_final(&self) -> io::Result<Decision> {
        let decision = self
            .0
            .publish_final(Decision::Abort, ORIGIN_ABORT_STAGING.into())?;
        self.1.store(true, Ordering::Release);
        Ok(decision)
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
    pub(crate) fn open(token: Token) -> io::Result<(Self, String)> {
        Self::open_in(&profile_root()?, token)
    }

    fn open_in(root: &Path, token: Token) -> io::Result<(Self, String)> {
        if Token::parse(token.as_str()).is_none() {
            return Err(invalid("transfer token is malformed"));
        }
        let directory = child_directory(root, token.as_str(), false, false)?;
        let claim_file = new_file(&directory, CLAIMED)?;
        let claim = Self::read_claim(&directory, token);
        drop(claim_file);
        if claim.is_err() {
            let _ = remove_entry(&directory, CLAIMED);
        }
        claim
    }

    fn read_claim(directory: &Path, token: Token) -> io::Result<(Self, String)> {
        let mut file = open_file(directory, REQUEST, FILE_SHARE_READ)?;
        let metadata = file.metadata()?;
        let age = metadata.modified()?.elapsed();
        if age.map_or(true, |elapsed| elapsed > NEW_OFFER_LIFETIME) {
            return Err(invalid("transfer offer has expired"));
        }
        let (payload, body, fingerprint) = read_frame(&mut file, metadata.len(), &token)?;
        drop(file);
        let exchange = Exchange {
            fingerprint,
            directory: directory.to_path_buf(),
            token,
        };
        if exchange.decision()? != Decision::Pending {
            return Err(invalid("transfer offer has already ended"));
        }
        Ok((Self { exchange, payload }, body))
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

    /// After publishing COMPLETED never infer ownership from an expired timer.
    pub(crate) fn poll_final(&self, expired: bool) -> io::Result<Decision> {
        match self.exchange.read_marker(FINAL)? {
            Some(Decision::Pending) => Err(invalid("invalid final decision")),
            Some(decision) => Ok(decision),
            None if expired => self
                .exchange
                .publish_final(Decision::Abort, ABORT_STAGING.into()),
            None => Ok(Decision::Pending),
        }
    }

    pub(crate) fn finish(self) -> io::Result<()> {
        // The sender might already have staged a commit. Keep FINAL Abort
        // until that sender has observed its exact child's exit and reclaimed.
        if !self.completion_acknowledged()?
            && (self.exchange.completed()? || self.decision()? != Decision::Abort)
        {
            return Err(invalid("cannot remove an unsettled transfer"));
        }
        self.exchange.reclaim()
    }
}

#[cfg(test)]
pub(crate) use tests::roundtrip;

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Tab {
        caret: (usize, usize),
        scroll: (f32, f32),
    }

    fn directory() -> PathBuf {
        let parent = env::temp_dir().canonicalize().unwrap();
        child_directory(&parent, Token::random().unwrap().as_str(), true, true).unwrap()
    }

    pub(crate) fn roundtrip<T: Serialize + DeserializeOwned + Clone>(
        payload: &T,
        body: &str,
    ) -> (T, String) {
        let root = directory();
        let offer = Offer::create_in(&root, payload, body).unwrap();
        let (claim, text) = Claim::<T>::open_in(&root, offer.token().clone()).unwrap();
        let decoded = claim.payload().clone();
        offer.abort().unwrap();
        claim.finish().unwrap();
        fs::remove_dir(root).unwrap();
        (decoded, text)
    }

    fn completed_pair(root: &Path) -> (Offer, Claim<u64>) {
        let offer = Offer::create_in(root, &23u64, "unsaved").unwrap();
        let (receiver, body) = Claim::<u64>::open_in(root, offer.token().clone()).unwrap();
        assert_eq!(body, "unsaved");
        receiver.acknowledge().unwrap();
        offer.commit().unwrap();
        receiver.accept().unwrap();
        offer.release().unwrap();
        receiver.complete().unwrap();
        (offer, receiver)
    }

    #[test]
    fn receiver_deadline_before_staged_commit_cannot_retire_both_sides() {
        let root = directory();
        let (offer, receiver) = completed_pair(&root);
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let observed = closed.clone();
        COMMIT_STAGED.set(Some(Box::new(move || {
            assert!(
                receiver
                    .exchange
                    .directory
                    .join(staged_marker(FINAL))
                    .is_file()
            );
            assert!(receiver.exchange.completed().unwrap());
            assert!(!receiver.completion_acknowledged().unwrap());
            let decision = receiver.poll_final(true);
            eprintln!("receiver deadline after COMPLETED, before Commit publication: {decision:?}");
            observed.set(matches!(decision, Ok(Decision::Abort)));
        })));
        let sent = offer.acknowledge_completion();
        eprintln!(
            "source acknowledgement={sent:?}, receiver_cleanup={}",
            closed.get()
        );
        assert!(COMMIT_STAGED.take().is_none());
        let marker = offer.0.read_marker(FINAL).unwrap();
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
        assert!(
            !(closed.get() && sent.is_ok()),
            "source and receiver both retired"
        );
        assert!(closed.get() && sent.is_err());
        assert_eq!(marker, Some(Decision::Abort));
    }

    #[test]
    fn commit_wins_even_if_timeout_already_started_and_origin_rechecks() {
        let root = directory();
        let (origin, receiver) = completed_pair(&root);
        assert_eq!(receiver.poll_final(false).unwrap(), Decision::Pending);
        origin.acknowledge_completion().unwrap();
        // The losing writer must resolve an AlreadyExists against the bound receipt.
        assert_eq!(
            receiver
                .exchange
                .publish_final(Decision::Abort, ABORT_STAGING.into())
                .unwrap(),
            Decision::Commit
        );
        assert_eq!(receiver.poll_final(true).unwrap(), Decision::Commit);
        origin.acknowledge_completion().unwrap();
        assert!(origin.abort().is_err());
        receiver.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unreadable_abort_staging_then_late_commit_can_be_rechecked() {
        let root = directory();
        let (origin, receiver) = completed_pair(&root);
        let receiver = std::rc::Rc::new(receiver);
        let waiting = receiver.clone();
        drop(new_file(&origin.0.directory, ABORT_STAGING).unwrap());
        COMMIT_STAGED.set(Some(Box::new(move || {
            assert!(
                waiting
                    .exchange
                    .directory
                    .join(staged_marker(FINAL))
                    .is_file()
            );
            assert!(waiting.poll_final(true).is_err());
            assert_eq!(waiting.exchange.read_marker(FINAL).unwrap(), None);
        })));
        origin.acknowledge_completion().unwrap();
        assert!(COMMIT_STAGED.take().is_none());
        assert_eq!(receiver.poll_final(true).unwrap(), Decision::Commit);
        assert_eq!(origin.cancel_or_read_final().unwrap(), Decision::Commit);
        std::rc::Rc::into_inner(receiver).unwrap().finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn receiver_abort_survives_finish_and_repeated_source_decisions() {
        let root = directory();
        let (offer, receiver) = completed_pair(&root);
        drop(new_file(&offer.0.directory, ORIGIN_ABORT_STAGING).unwrap());
        assert_eq!(receiver.poll_final(true).unwrap(), Decision::Abort);
        assert!(receiver.finish().is_err());
        assert!(offer.acknowledge_completion().is_err());
        offer.abort().unwrap();
        assert_eq!(offer.0.read_marker(FINAL).unwrap(), Some(Decision::Abort));
        assert!(offer.acknowledge_completion().is_err());
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn failed_abort_and_foreign_final_do_not_authorize_retirement() {
        let root = directory();
        let (offer, receiver) = completed_pair(&root);
        drop(new_file(&offer.0.directory, ABORT_STAGING).unwrap());
        assert!(receiver.poll_final(true).is_err());
        assert_eq!(offer.0.read_marker(FINAL).unwrap(), None);
        let wrong = Marker {
            token: offer.token().clone(),
            fingerprint: [0; 32],
            decision: Decision::Commit,
        };
        fs::write(
            offer.0.directory.join(FINAL),
            serde_json::to_vec(&wrong).unwrap(),
        )
        .unwrap();
        assert!(receiver.poll_final(true).is_err());
        assert!(offer.acknowledge_completion().is_err());
        assert!(receiver.finish().is_err());
        assert!(offer.0.directory.join(REQUEST).exists());
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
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

    fn read_during_rename(marker: &str) {
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_WRITE};

        let root = directory();
        let origin = Offer::create_in(&root, &23u64, "unsaved").unwrap();
        let (receiver, body) = Claim::<u64>::open_in(&root, origin.token().clone()).unwrap();
        assert_eq!(body, "unsaved");
        receiver.acknowledge().unwrap();
        if marker == ACCEPTED {
            origin.commit().unwrap();
            receiver.accept().unwrap();
        }

        // The published name can be visible before the renamer closes its
        // DELETE handle. Reproduce just that overlap, without a timing race.
        let path = origin.0.directory.join(marker);
        let renamer = OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();
        let read = if marker == ACK {
            origin.acknowledged()
        } else {
            origin.accepted()
        };
        eprintln!("{marker} with live DELETE handle: {read:?}");
        assert!(read.unwrap());
        if marker == ACK {
            origin.commit().unwrap();
            receiver.accept().unwrap();
        }
        origin.release().unwrap();
        drop(renamer);

        let writer = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();
        assert_eq!(
            origin.0.read_marker(marker).unwrap_err().raw_os_error(),
            Some(32)
        );
        drop(writer);
        assert!(origin.0.mark(marker, Decision::Abort).is_err());
        assert_eq!(
            origin.0.read_marker(marker).unwrap(),
            Some(Decision::Commit)
        );
        receiver.complete().unwrap();
        origin.acknowledge_completion().unwrap();
        assert!(receiver.completion_acknowledged().unwrap());
        receiver.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn marker_sharing_does_not_relax_request_access_or_receipt_binding() {
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_WRITE};
        let root = directory();
        let origin = Offer::create_in(&root, &23u64, "unsaved").unwrap();
        let dir = &origin.0.directory;
        let deleting = OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(dir.join(REQUEST))
            .unwrap();
        assert_eq!(
            Claim::<u64>::open_in(&root, origin.token().clone())
                .err()
                .unwrap()
                .raw_os_error(),
            Some(32)
        );
        drop(deleting);
        let (receiver, _) = Claim::<u64>::open_in(&root, origin.token().clone()).unwrap();
        receiver.acknowledge().unwrap();
        let mut foreign: Marker =
            serde_json::from_slice(&fs::read(dir.join(ACK)).unwrap()).unwrap();
        foreign.fingerprint[0] ^= 1;
        fs::write(dir.join(ACK), serde_json::to_vec(&foreign).unwrap()).unwrap();
        assert_eq!(
            origin.acknowledged().unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(origin.commit().is_err());
        assert_eq!(receiver.decision().unwrap(), Decision::Pending);
        drop(receiver);
        origin.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn published_ack_is_readable_while_rename_handle_remains_open() {
        read_during_rename(ACK);
    }

    #[test]
    fn published_accepted_is_readable_while_rename_handle_remains_open() {
        read_during_rename(ACCEPTED);
    }

    #[test]
    fn acknowledgement_requires_the_unique_mounted_offer() {
        let root = directory();
        let draft = Tab {
            caret: (3, 4),
            scroll: (0.0, 320.0),
        };
        let body = "尚未保存\r\n下一行\n\u{1f642}";
        let origin = Offer::create_in(&root, &draft, body).unwrap();
        assert!(!origin.acknowledged().unwrap());
        assert!(origin.commit().is_err());
        let (receiver, received_body) =
            Claim::<Tab>::open_in(&root, origin.token().clone()).unwrap();
        assert_eq!(receiver.payload(), &draft);
        assert_eq!(received_body, body);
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
        let offer = Offer::create_in(&root, &17u64, "").unwrap();
        let directory = root.join(offer.token().as_str());
        let old = serde_json::json!({"protocol": 4, "token": offer.token(), "payload": 17});
        fs::write(directory.join(REQUEST), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(Claim::<u64>::open_in(&root, offer.token().clone()).is_err());
        assert!(!directory.join(CLAIMED).exists());
        assert!(!directory.join(ACK).exists());
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn invalid_frames_release_the_claim_without_an_acknowledgement() {
        let root = directory();
        let offer = Offer::create_in(&root, &17u64, "body").unwrap();
        let directory = root.join(offer.token().as_str());
        let request = directory.join(REQUEST);
        let framed = fs::read(&request).unwrap();
        let mut bad_magic = framed.clone();
        bad_magic[FRAME_MAGIC.len() - 1] ^= 1;
        let mut bad_body_len = framed.clone();
        bad_body_len[FRAME_MAGIC.len() + size_of::<u64>()..FRAME_HEADER_BYTES]
            .copy_from_slice(&u64::MAX.to_le_bytes());
        let mut bad_metadata_len = framed.clone();
        bad_metadata_len[FRAME_MAGIC.len()..FRAME_MAGIC.len() + size_of::<u64>()]
            .copy_from_slice(&(MAX_METADATA + 1).to_le_bytes());
        let mut bad_json = framed.clone();
        bad_json[FRAME_HEADER_BYTES] = b'!';
        let mut bad_utf8 = framed.clone();
        *bad_utf8.last_mut().unwrap() = 0xff;
        let mut trailing = framed.clone();
        trailing.push(0);
        let mut wrong_token = Vec::new();
        let mut wrong = offer.token().as_str().to_owned();
        let different_digit = if wrong.starts_with('0') { "1" } else { "0" };
        wrong.replace_range(..1, different_digit);
        let wrong = Token::parse(&wrong).unwrap();
        write_frame(&mut wrong_token, &wrong, &17u64, "body").unwrap();
        for (case, bytes) in [
            ("version", bad_magic.as_slice()),
            ("truncated header", &framed[..FRAME_HEADER_BYTES - 1]),
            ("truncated metadata", &framed[..FRAME_HEADER_BYTES + 1]),
            ("metadata budget", bad_metadata_len.as_slice()),
            ("overflowing body length", bad_body_len.as_slice()),
            ("invalid metadata", bad_json.as_slice()),
            ("truncated body", &framed[..framed.len() - 1]),
            ("invalid UTF-8", bad_utf8.as_slice()),
            ("trailing byte", trailing.as_slice()),
            ("different nonce", wrong_token.as_slice()),
        ] {
            fs::write(&request, bytes).unwrap();
            assert!(
                Claim::<u64>::open_in(&root, offer.token().clone()).is_err(),
                "{case}"
            );
            assert!(!directory.join(CLAIMED).exists(), "{case}");
            assert!(!directory.join(ACK).exists(), "{case}");
        }
        offer.abort().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn expired_offer_releases_the_claim_without_an_acknowledgement() {
        let root = directory();
        let offer = Offer::create_in(&root, &17u64, "").unwrap();
        let directory = root.join(offer.token().as_str());
        let stale = std::time::SystemTime::now()
            .checked_sub(NEW_OFFER_LIFETIME * 2)
            .unwrap();
        File::options()
            .write(true)
            .open(directory.join(REQUEST))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(stale))
            .unwrap();
        let error = Claim::<u64>::open_in(&root, offer.token().clone())
            .err()
            .expect("an expired offer must not be claimed");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "transfer offer has expired");
        assert!(!directory.join(CLAIMED).exists());
        assert!(!directory.join(ACK).exists());
        offer.abort().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn same_length_body_change_cannot_acknowledge_the_original_offer() {
        let root = directory();
        let offer = Offer::create_in(&root, &17u64, "body").unwrap();
        let directory = root.join(offer.token().as_str());
        let request = directory.join(REQUEST);
        let mut framed = fs::read(&request).unwrap();
        *framed.last_mut().unwrap() = b'!';
        fs::write(&request, framed).unwrap();
        let (receiver, body) = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        assert_eq!(body, "bod!");
        receiver.acknowledge().unwrap();
        assert!(offer.acknowledged().is_err());
        assert!(offer.commit().is_err());
        drop(receiver);
        offer.reclaim_after_receiver_exit().unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn relinquished_or_dead_receiver_cannot_keep_sensitive_temporary_content() {
        let root = directory();
        let unclaimed = Offer::create_in(&root, &17u64, "").unwrap();
        let token = unclaimed.token().clone();
        unclaimed.abort().unwrap();
        assert!(Claim::<u64>::open_in(&root, token.clone()).is_err());
        assert!(!root.join(token.as_str()).exists());
        let claimed = Offer::create_in(&root, &19u64, "").unwrap();
        let (receiver, body) = Claim::<u64>::open_in(&root, claimed.token().clone()).unwrap();
        assert_eq!(body, "");
        drop(receiver);
        claimed.reclaim_after_receiver_exit().unwrap();
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn fixed_commit_cannot_be_overwritten_by_concurrent_abort() {
        let root = directory();
        let offer = Offer::create_in(&root, &21u64, "").unwrap();
        let (receiver, _) = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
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
        let offer = Offer::create_in(&root, &23u64, "").unwrap();
        let (receiver, _) = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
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
        if receiver.completion_acknowledged().unwrap() {
            receiver.finish().unwrap();
        } else {
            assert!(receiver.finish().is_err());
            assert_eq!(offer.0.read_marker(FINAL).unwrap(), Some(Decision::Abort));
            offer.reclaim_after_receiver_exit().unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn receiver_can_observe_abort_after_initial_commit() {
        let root = directory();
        let offer = Offer::create_in(&root, &31u64, "").unwrap();
        let (receiver, _) = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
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
        let offer = Offer::create_in(&root, &17u64, "").unwrap();
        let (claim, _) = Claim::<u64>::open_in(&root, offer.token().clone()).unwrap();
        offer.abort().unwrap();
        assert!(claim.acknowledge().is_err());
        assert!(offer.commit().is_err());
        assert_eq!(claim.decision().unwrap(), Decision::Abort);
        claim.finish().unwrap();
        fs::remove_dir(root).unwrap();
    }
}
