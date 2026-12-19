//! Identity and trust checks for an update to the currently installed MSIX.

mod device_family;

use device_family::DeviceFamily;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::update_release::{Offer, client};

const PACKAGE_NS: &str = "http://schemas.microsoft.com/appx/manifest/foundation/windows10";
const MANIFEST_LIMIT: u64 = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    name: String,
    publisher: String,
    pub(super) version: [u16; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VerifyError {
    Checksum,
    InvalidPackage,
    WrongIdentity,
    WrongVersion,
    UnknownSystem,
    WrongDeviceFamily,
    WindowsTooOld {
        minimum: [u16; 4],
        current: [u16; 4],
    },
    Untrusted(i32),
}

impl VerifyError {
    pub(super) fn message(self) -> String {
        match self {
            Self::Checksum => {
                crate::i18n::text("updatePackage.theDownloadSizeOrShaTheRelease").into()
            }
            Self::InvalidPackage => {
                crate::i18n::text("updatePackage.invalidUpdatePackageFormat").into()
            }
            Self::WrongIdentity => {
                crate::i18n::text("updatePackage.thePackageIdentityPublisherOrNotMatch").into()
            }
            Self::WrongVersion => {
                crate::i18n::text("updatePackage.thePackageDoesNotMatchNewerVersion").into()
            }
            Self::UnknownSystem => {
                crate::i18n::text("updatePackage.cannotReadTheWindowsDeviceUpdateStopped").into()
            }
            Self::WrongDeviceFamily => {
                crate::i18n::text("updatePackage.thePackageDoesNotSupportDeviceFamily").into()
            }
            Self::WindowsTooOld {
                minimum: [a, b, c, d],
                current: [w, x, y, z],
            } => crate::i18n::format(
                "updatePackage.required",
                &[
                    ("a", &a),
                    ("b", &b),
                    ("c", &c),
                    ("d", &d),
                    ("w", &w),
                    ("x", &x),
                    ("y", &y),
                    ("z", &z),
                ],
            ),
            Self::Untrusted(status) => crate::i18n::format(
                "updatePackage.signature",
                &[("code", &format!("{:08X}", status as u32))],
            ),
        }
    }
}

pub(super) enum DownloadError {
    Verification(VerifyError),
    Other(String),
}

impl DownloadError {
    pub(super) fn message(self) -> String {
        match self {
            Self::Verification(error) => error.message(),
            Self::Other(message) => message,
        }
    }
}

impl From<String> for DownloadError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl Identity {
    pub(super) fn current() -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
            Storage::Packaging::Appx::{GetCurrentPackageId, PACKAGE_ID},
        };
        let mut size = 0;
        // Query size before supplying a buffer Windows populates with its
        // package identity and two strings that point inside that buffer.
        if unsafe { GetCurrentPackageId(&mut size, std::ptr::null_mut()) }
            != ERROR_INSUFFICIENT_BUFFER
            || (size as usize) < std::mem::size_of::<PACKAGE_ID>()
            || size > 65_536
        {
            return None;
        }
        let mut buffer = vec![0_usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        let base = buffer.as_mut_ptr().cast::<u8>();
        if unsafe { GetCurrentPackageId(&mut size, base) } != ERROR_SUCCESS {
            return None;
        }
        // PACKAGE_ID is packed on x64. Read by value, and accept only string
        // addresses inside the Windows-owned output data.
        let package = unsafe { base.cast::<PACKAGE_ID>().read_unaligned() };
        if package.processorArchitecture != 9 {
            return None;
        }
        let string = |pointer: *const u16| {
            let offset = (pointer as usize).checked_sub(base as usize)?;
            let remaining = (size as usize).checked_sub(offset)?;
            if !offset.is_multiple_of(2) || remaining < 2 {
                return None;
            }
            // This is inside our still-live buffer, with an even byte
            // offset, and bounded by the returned length.
            let chars = unsafe { std::slice::from_raw_parts(pointer, remaining / 2) };
            let end = chars.iter().position(|&char| char == 0)?;
            String::from_utf16(&chars[..end])
                .ok()
                .filter(|s| !s.is_empty())
        };
        // The package version ABI exposes the same value as four u16s.
        let raw = unsafe { package.version.Anonymous.Anonymous };
        Some(Self {
            name: string(package.name)?,
            publisher: string(package.publisher)?,
            version: [raw.Major, raw.Minor, raw.Build, raw.Revision],
        })
    }
}

fn parse_version(raw: &str) -> Option<[u16; 4]> {
    let mut pieces = raw.split('.');
    let version = [
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
        pieces.next()?.parse().ok()?,
    ];
    pieces.next().is_none().then_some(version)
}

fn verify_manifest(
    raw: &str,
    current: &Identity,
    expected: &semver::Version,
    device: &DeviceFamily,
) -> Result<[u16; 4], VerifyError> {
    let document = roxmltree::Document::parse(raw).map_err(|_| VerifyError::InvalidPackage)?;
    let package = document.root_element();
    if !package.has_tag_name((PACKAGE_NS, "Package")) {
        return Err(VerifyError::InvalidPackage);
    }
    let mut identities = package
        .children()
        .filter(|node| node.has_tag_name((PACKAGE_NS, "Identity")));
    let identity = identities
        .next()
        .filter(|_| identities.next().is_none())
        .ok_or(VerifyError::InvalidPackage)?;
    if identity.attribute("Name") != Some(current.name.as_str())
        || identity.attribute("Publisher") != Some(current.publisher.as_str())
        || identity.attribute("ProcessorArchitecture") != Some("x64")
        || identity
            .attribute("ResourceId")
            .is_some_and(|resource| !resource.is_empty())
    {
        return Err(VerifyError::WrongIdentity);
    }
    let version = identity
        .attribute("Version")
        .and_then(parse_version)
        .ok_or(VerifyError::WrongVersion)?;
    if version <= current.version
        || version[..3].iter().copied().map(u64::from).ne([
            expected.major,
            expected.minor,
            expected.patch,
        ])
        || !expected.pre.is_empty()
        || !expected.build.is_empty()
    {
        return Err(VerifyError::WrongVersion);
    }
    device.check_manifest(package)?;
    Ok(version)
}

pub(super) fn verify_payload<R: Read + Seek>(
    mut file: R,
    current: &Identity,
    offer: &Offer,
) -> Result<[u16; 4], VerifyError> {
    let mut hash = Sha256::new();
    let actual = std::io::copy(&mut file.by_ref().take(offer.bytes + 1), &mut hash)
        .map_err(|_| VerifyError::InvalidPackage)?;
    if actual != offer.bytes || <[u8; 32]>::from(hash.finalize()) != offer.sha256 {
        return Err(VerifyError::Checksum);
    }
    file.rewind().map_err(|_| VerifyError::InvalidPackage)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| VerifyError::InvalidPackage)?;
    for entry in ["AppxManifest.xml", "AppxSignature.p7x"] {
        if archive
            .file_names()
            .filter_map(Result::ok)
            .filter(|name| name.eq_ignore_ascii_case(entry))
            .count()
            != 1
        {
            return Err(VerifyError::InvalidPackage);
        }
    }
    let mut manifest = String::new();
    archive
        .by_name("AppxManifest.xml")
        .map_err(|_| VerifyError::InvalidPackage)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_string(&mut manifest)
        .map_err(|_| VerifyError::InvalidPackage)?;
    if manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(VerifyError::InvalidPackage);
    }
    verify_manifest(
        &manifest,
        current,
        &offer.version,
        &DeviceFamily::current()?,
    )
}

pub(super) fn verify_windows_trust(file: &Path) -> Result<(), VerifyError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::*;
    let path = file
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // The file path and the structures it references live through both
    // calls. Closing also releases provider state on a failed validation.
    let status = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action,
            (&mut trust as *mut WINTRUST_DATA).cast(),
        )
    };
    trust.dwStateAction = WTD_STATEACTION_CLOSE;
    let _ = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action,
            (&mut trust as *mut WINTRUST_DATA).cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(VerifyError::Untrusted(status))
    }
}

/// A private one-use directory. On cancel or error remove only its own
/// file, never a directory tree or data under the installed application.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Staged {
    directory: PathBuf,
    native: bool,
    pub(super) offer: Offer,
    pub(super) package_version: [u16; 4],
}

impl Staged {
    #[cfg(test)]
    pub(super) fn fixture(directory: PathBuf) -> Self {
        Self {
            directory,
            native: false,
            offer: Offer {
                version: semver::Version::new(0, 6, 1),
                notes: String::new(),
                source: "offline-fixture-no-uri".into(),
                bytes: 0,
                sha256: [0; 32],
            },
            package_version: [0, 6, 1, 0],
        }
    }

    pub(super) fn path(&self) -> PathBuf {
        self.directory.join(if self.native {
            "texzi-update.nsh.zip"
        } else {
            "texzi-update.msix"
        })
    }

    pub(super) fn stage_name(&self) -> &str {
        self.directory
            .file_name()
            .and_then(|name| name.to_str())
            .expect("the staging folder name is generated from ASCII digits")
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
        let _ = fs::remove_dir(&self.directory);
    }
}

pub(super) fn download(
    native: bool,
    offer: Offer,
    cancelled: &AtomicBool,
    received: &AtomicU64,
) -> Result<Staged, DownloadError> {
    stage_from(native, offer, cancelled, received, |source| {
        client(Duration::from_secs(90))
            .get(source)
            .header("User-Agent", concat!("Texzi/", env!("CARGO_PKG_VERSION")))
            .call()
            .map(|response| response.into_body().into_reader())
            .map_err(|_| {
                crate::i18n::text("updatePackage.cannotDownloadTheUpdateCheckYourConnection")
                    .to_owned()
            })
    })
}

fn stage_from<R: Read>(
    native: bool,
    offer: Offer,
    cancelled: &AtomicBool,
    received: &AtomicU64,
    open: impl FnOnce(&str) -> Result<R, String>,
) -> Result<Staged, DownloadError> {
    let current = if native {
        if super::update_native::public_key().is_none()
            || !super::update_native::installation().is_some_and(|app| app.can_install())
        {
            return Err(crate::i18n::text("updates.nativeBlocked").to_owned().into());
        }
        None
    } else {
        Some(Identity::current().ok_or_else(|| {
            crate::i18n::text("updatePackage.couldNotVerifyTheInstalledPackageIdentity").to_owned()
        })?)
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| crate::i18n::text("updatePackage.invalidSystemTime").to_owned())?
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "texzi-update-{}-{time}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path)
        .map_err(|error| crate::i18n::format("updatePackage.download", &[("error", &error)]))?;
    let mut staged = Staged {
        directory: path,
        native,
        offer,
        package_version: [0; 4],
    };
    let assert_live = || {
        if cancelled.load(Ordering::Acquire) {
            Err(crate::i18n::text("updatePackage.downloadCanceled").to_owned())
        } else {
            Ok(())
        }
    };
    assert_live()?;
    let mut stream = open(&staged.offer.source)?.take(staged.offer.bytes + 1);
    let mut file = File::create_new(staged.path())
        .map_err(|error| crate::i18n::format("updatePackage.stage", &[("error", &error)]))?;
    let mut native_check = native.then(|| super::update_native::verifier(&staged.offer));
    let checksum_error = || DownloadError::Verification(VerifyError::Checksum);
    let mut block = [0; 64 * 1024];
    loop {
        assert_live()?;
        let count = stream
            .read(&mut block)
            .map_err(|_| crate::i18n::text("updatePackage.downloadInterrupted").to_owned())?;
        if count == 0 {
            break;
        }
        assert_live()?;
        if let Some(check) = &mut native_check {
            check
                .update(&block[..count])
                .map_err(|_| checksum_error())?;
        }
        file.write_all(&block[..count])
            .map_err(|error| crate::i18n::format("updatePackage.stage", &[("error", &error)]))?;
        received.fetch_add(count as u64, Ordering::Release);
    }
    file.sync_all()
        .map_err(|error| crate::i18n::format("updatePackage.sync", &[("error", &error)]))?;
    drop(file);
    assert_live()?;
    if let Some(check) = native_check {
        check.finish().map_err(|_| checksum_error())?;
        let mut package = File::open(staged.path()).map_err(|_| checksum_error())?;
        super::update_native::verify_archive(&mut package, &staged.offer)
            .map_err(|_| DownloadError::Verification(VerifyError::InvalidPackage))?;
        assert_live()?;
        return Ok(staged);
    }
    staged.package_version = verify_payload(
        File::open(staged.path())
            .map_err(|error| crate::i18n::format("updatePackage.read", &[("error", &error)]))?,
        &current.expect("MSIX requires an OS identity"),
        &staged.offer,
    )
    .map_err(DownloadError::Verification)?;
    verify_windows_trust(&staged.path()).map_err(DownloadError::Verification)?;
    assert_live()?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msix_requires_the_same_publisher_and_a_newer_matching_x64_version() {
        let current = Identity {
            name: "Texzi.UpdateLab".into(),
            publisher: "CN=Texzi Update Lab".into(),
            version: [0, 5, 4, 0],
        };
        let version = semver::Version::new(0, 5, 5);
        let device = DeviceFamily {
            name: "Windows.Desktop".into(),
            version: [10, 0, 19045, 0],
        };
        let manifest = format!(
            r#"<Package xmlns="{PACKAGE_NS}"><Identity Name="Texzi.UpdateLab" Publisher="CN=Texzi Update Lab" ProcessorArchitecture="x64" Version="0.5.5.0"/><Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0"/></Dependencies></Package>"#
        );
        let verify = |xml: &str| verify_manifest(xml, &current, &version, &device);
        assert_eq!(verify(&manifest), Ok([0, 5, 5, 0]));
        assert_eq!(
            verify(&manifest.replace("10.0.19041.0", "10.0.22621.0")),
            Err(VerifyError::WindowsTooOld {
                current: device.version,
                minimum: [10, 0, 22621, 0],
            })
        );
        assert_eq!(
            verify(&manifest.replace("x64", "arm64")),
            Err(VerifyError::WrongIdentity)
        );
        assert_eq!(
            verify(&manifest.replace("CN=Texzi Update Lab", "CN=Other")),
            Err(VerifyError::WrongIdentity)
        );
        assert_eq!(
            verify(&manifest.replace("0.5.5.0", "0.5.4.0")),
            Err(VerifyError::WrongVersion)
        );
        assert_eq!(
            verify(&manifest.replace("0.5.5.0", "0.5.6.0")),
            Err(VerifyError::WrongVersion)
        );
    }
}
