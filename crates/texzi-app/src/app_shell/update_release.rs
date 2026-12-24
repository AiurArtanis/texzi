//! A release offer is accepted only from the Texzi release and checksum assets.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;

pub(super) const RELEASE_PAGE: &str = "https://github.com/AiurArtanis/texzi/releases/latest";
const RELEASE_API: &str = "https://api.github.com/repos/AiurArtanis/texzi/releases/latest";
const DOWNLOAD_ROOT: &str = "https://github.com/AiurArtanis/texzi/releases/download";
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Distribution {
    Portable,
    Installed, // Windows MSIX identity
    Native,    // per-user Windows installer
}

impl Distribution {
    pub(super) fn running() -> Self {
        use windows_sys::Win32::{
            Foundation::ERROR_INSUFFICIENT_BUFFER,
            Storage::Packaging::Appx::GetCurrentPackageFullName,
        };
        let mut length = 0;
        // A package identity is issued by Windows, not inferred from a
        // directory name or an editable sidecar.
        let status = unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) };
        if status == ERROR_INSUFFICIENT_BUFFER && length > 1 {
            Self::Installed
        } else if super::update_native::installation().is_some() {
            Self::Native
        } else {
            Self::Portable
        }
    }

    fn matches(self, name: &str) -> bool {
        let extension = match self {
            Self::Portable => ".zip",
            Self::Installed => ".msix",
            Self::Native => return false, // selected from signed manifest below
        };
        let Some(identity) = name
            .strip_prefix("texzi-")
            .and_then(|name| name.strip_suffix(&format!("-win-x64{extension}")))
        else {
            return false;
        };
        !identity.is_empty()
            && identity.len() <= 40
            && identity.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) version: semver::Version,
    pub(super) notes: String,
    pub(super) source: String,
    pub(super) bytes: u64,
    pub(super) sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CheckError {
    Timeout,
    Network,
    InvalidRelease,
    WrongPackage,
    InvalidChecksum,
}

impl CheckError {
    pub(super) fn message(self) -> &'static str {
        crate::i18n::text(self.resource())
    }

    pub(super) fn resource(self) -> &'static str {
        match self {
            Self::Timeout => "updates.timeout",
            Self::Network => "release.couldNotConnectToTheTryAgain",
            Self::InvalidRelease => "release.invalidReleaseVersionOrSource",
            Self::WrongPackage => "release.noWindowsX64UpdateIsInstallationType",
            Self::InvalidChecksum => "release.theReleasePackageDoesNot256Manifest",
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}

impl Asset {
    fn expected_url(&self, tag: &str) -> Result<String, CheckError> {
        let url = format!("{DOWNLOAD_ROOT}/{tag}/{}", self.name);
        if self.browser_download_url == url {
            Ok(url)
        } else {
            Err(CheckError::InvalidRelease)
        }
    }

    fn sha256(&self) -> Result<[u8; 32], CheckError> {
        self.digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .and_then(parse_hash)
            .ok_or(CheckError::InvalidChecksum)
    }
}

fn parse_hash(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = [0; 32];
    for (index, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(hash)
}

fn unique_asset(release: &Release, matches: impl Fn(&Asset) -> bool) -> Result<&Asset, CheckError> {
    let mut found = release.assets.iter().filter(|asset| matches(asset));
    match (found.next(), found.next()) {
        (Some(asset), None) => Ok(asset),
        _ => Err(CheckError::WrongPackage),
    }
}

fn listed_checksum(bytes: &[u8], package: &str) -> Option<[u8; 32]> {
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    let mut matching = text.lines().filter_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == package).then_some(hash)
    });
    let hash = parse_hash(matching.next()?)?;
    matching.next().is_none().then_some(hash)
}

fn read_offer(
    current: &semver::Version,
    distribution: Distribution,
    read: impl Fn(&str, u64) -> Result<Vec<u8>, CheckError>,
) -> Result<Option<Offer>, CheckError> {
    let release: Release = serde_json::from_slice(&read(RELEASE_API, 1024 * 1024)?)
        .map_err(|_| CheckError::InvalidRelease)?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .and_then(|value| semver::Version::parse(value).ok())
        .filter(|version| version.pre.is_empty() && version.build.is_empty())
        .ok_or(CheckError::InvalidRelease)?;
    if release.draft || release.prerelease {
        return Err(CheckError::InvalidRelease);
    }
    // The manually installed build2 follows the stable base despite SemVer ordering.
    if version <= *current
        || (current.to_string() == "0.7.2-build2" && version == semver::Version::new(0, 7, 2))
    {
        return Ok(None);
    }
    if !cfg!(target_arch = "x86_64") {
        return Err(CheckError::WrongPackage);
    }
    if distribution == Distribution::Native {
        return native_offer(&release, &version, current, read);
    }
    let package = unique_asset(&release, |asset| distribution.matches(&asset.name))?;
    if package.size == 0 || package.size > MAX_PACKAGE {
        return Err(CheckError::WrongPackage);
    }
    let source = package.expected_url(&release.tag_name)?;
    let sha256 = package.sha256()?;
    let checksums = unique_asset(&release, |asset| asset.name == "SHA256SUMS.txt")
        .map_err(|_| CheckError::InvalidChecksum)?;
    let manifest = read(&checksums.expected_url(&release.tag_name)?, 64 * 1024)?;
    if <[u8; 32]>::from(Sha256::digest(&manifest)) != checksums.sha256()?
        || listed_checksum(&manifest, &package.name) != Some(sha256)
    {
        return Err(CheckError::InvalidChecksum);
    }
    Ok(Some(Offer {
        version,
        notes: release
            .body
            .as_deref()
            .unwrap_or_default()
            .chars()
            .take(1600)
            .collect(),
        source,
        bytes: package.size,
        sha256,
    }))
}

fn native_offer(
    release: &Release,
    version: &semver::Version,
    current: &semver::Version,
    read: impl Fn(&str, u64) -> Result<Vec<u8>, CheckError>,
) -> Result<Option<Offer>, CheckError> {
    use nsh_updater::{MANIFEST, SIGNATURE};
    let key = super::update_native::public_key().ok_or(CheckError::InvalidChecksum)?;
    let metadata = |name: &str, limit| {
        let asset = unique_asset(release, |asset| asset.name == name)?;
        if asset.size == 0 || asset.size > limit {
            return Err(CheckError::InvalidRelease);
        }
        let bytes = read(&asset.expected_url(&release.tag_name)?, limit)?;
        if bytes.len() as u64 != asset.size
            || <[u8; 32]>::from(Sha256::digest(&bytes)) != asset.sha256()?
        {
            return Err(CheckError::InvalidChecksum);
        }
        Ok(bytes)
    };
    let manifest = metadata(MANIFEST, 256 * 1024)?;
    let sig = metadata(SIGNATURE, 1024)?;
    let mut config = nsh_updater::Config::default();
    config.public_key = Some(key.into());
    config.github = Some("AiurArtanis/texzi".into());
    config.version = current.to_string();
    config.id = super::update_native::ID.into();
    config.validate().map_err(|_| CheckError::InvalidChecksum)?;
    let available = config
        .check(&manifest, Some(&sig), &nsh_updater::platform())
        .map_err(|_| CheckError::InvalidChecksum)?
        .ok_or(CheckError::WrongPackage)?;
    // NSH allows changing id and relative URLs. Texzi deliberately does neither.
    let signed: nsh_updater::Manifest =
        serde_json::from_slice(&manifest).map_err(|_| CheckError::InvalidRelease)?;
    let asset = signed
        .platforms
        .get("windows-x86_64")
        .ok_or(CheckError::WrongPackage)?;
    let name = format!("texzi-v{version}-win-x64.nsh.zip");
    let package = unique_asset(release, |a| a.name == name)?;
    let source = package.expected_url(&release.tag_name)?;
    let sha256 = package.sha256()?;
    if signed.platforms.len() != 1
        || signed.id != config.id
        || signed.version != version.to_string()
        || signed.package.is_some()
        || !asset.deltas.is_empty()
        || asset.url != source
        || available.url != source
        || package.size == 0
        || package.size > MAX_PACKAGE
        || available.size != Some(package.size)
    {
        return Err(CheckError::WrongPackage);
    }
    if available.sha256.as_deref().and_then(parse_hash) != Some(sha256) {
        return Err(CheckError::InvalidChecksum);
    }
    Ok(Some(Offer {
        version: version.clone(),
        notes: available
            .notes
            .unwrap_or_default()
            .chars()
            .take(1600)
            .collect(),
        source,
        bytes: package.size,
        sha256,
    }))
}

pub(super) fn check(
    distribution: Distribution,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Option<Offer>, CheckError> {
    let current =
        semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo supplies a valid version");
    let agent = client(Duration::from_secs(15));
    read_offer(&current, distribution, |url, limit| {
        // Do not start the next metadata request when the previous one was
        // cancelled (including a policy change while its HTTP read was pending).
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(CheckError::Network);
        }
        agent
            .get(url)
            .header("User-Agent", concat!("Texzi/", env!("CARGO_PKG_VERSION")))
            .call()
            .and_then(|mut response| response.body_mut().with_config().limit(limit).read_to_vec())
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => CheckError::Timeout,
                ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                    CheckError::Timeout
                }
                _ => CheckError::Network,
            })
    })
}

pub(super) fn client(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(4)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn manual_build_skips_its_base_but_checks_later_stable_assets() {
        let current = semver::Version::parse("0.7.2-build2").unwrap();
        let check = |tag: &str| {
            read_offer(&current, Distribution::Portable, |url, _| {
                assert_eq!(url, RELEASE_API);
                Ok(
                    json!({"tag_name":tag,"draft":false,"prerelease":false,"assets":[]})
                        .to_string()
                        .into_bytes(),
                )
            })
        };
        assert_eq!(check("v0.7.2"), Ok(None));
        assert_eq!(check("v0.7.2-build2"), Err(CheckError::InvalidRelease));
        assert_eq!(check("v0.7.3"), Err(CheckError::WrongPackage));
    }

    #[test]
    fn installer_does_not_accept_a_portable_or_unsigned_release() {
        let version = semver::Version::new(0, 7, 0);
        let release = json!({"tag_name":"v0.7.1","draft":false,"prerelease":false,"assets":[]});
        let result = read_offer(&version, Distribution::Native, |url, _| {
            assert_eq!(url, RELEASE_API);
            Ok(release.to_string().into_bytes())
        });
        assert!(matches!(
            result,
            Err(CheckError::InvalidChecksum | CheckError::WrongPackage)
        ));
        assert_eq!(
            read_offer(
                &semver::Version::new(0, 7, 2),
                Distribution::Native,
                |_, _| Ok(release.to_string().into_bytes())
            ),
            Ok(None)
        );
        assert!(!Distribution::Portable.matches("texzi-v0.7.1-win-x64.nsh.zip"));
        assert!(!Distribution::Native.matches("texzi-123abcd-win-x64.zip"));
    }

    #[test]
    fn update_offers_only_the_newer_fixed_release_with_both_checksums() {
        let current = semver::Version::new(0, 5, 5);
        let asset = "texzi-f00dbad-win-x64.zip";
        let desired_hash = "ab".repeat(32);
        let manifest = format!("{desired_hash}  {asset}\r\n");
        let digest = format!("{:x}", Sha256::digest(manifest.as_bytes()));
        let asset_url = format!("{DOWNLOAD_ROOT}/v0.5.6/{asset}");
        let manifest_url = format!("{DOWNLOAD_ROOT}/v0.5.6/SHA256SUMS.txt");
        let release = json!({
            "tag_name": "v0.5.6", "draft": false, "prerelease": false, "body": "Change",
            "assets": [
                {"name": asset, "browser_download_url": asset_url,
                    "size": 3200, "digest": format!("sha256:{desired_hash}")},
                {"name": "SHA256SUMS.txt", "browser_download_url": manifest_url,
                    "size": manifest.len(), "digest": format!("sha256:{digest}")},
            ]
        });
        let offer = read_offer(&current, Distribution::Portable, |url, _| {
            if url == RELEASE_API {
                Ok(release.to_string().into_bytes())
            } else {
                assert_eq!(url, manifest_url);
                Ok(manifest.as_bytes().to_vec())
            }
        })
        .unwrap()
        .unwrap();
        assert_eq!(offer.source, asset_url);
        assert_eq!(offer.sha256, [0xab; 32]);
        assert_eq!(offer.version, semver::Version::new(0, 5, 6));

        let wrong_install_shape = read_offer(&current, Distribution::Installed, |url, _| {
            assert_eq!(url, RELEASE_API);
            Ok(release.to_string().into_bytes())
        });
        assert_eq!(wrong_install_shape, Err(CheckError::WrongPackage));
        let offline = read_offer(&current, Distribution::Portable, |_, _| {
            Err(CheckError::Network)
        });
        assert_eq!(offline, Err(CheckError::Network));
        let unexpected_checksum = read_offer(&current, Distribution::Portable, |url, _| {
            if url == RELEASE_API {
                Ok(release.to_string().into_bytes())
            } else {
                Ok(vec![0; 64])
            }
        });
        assert_eq!(unexpected_checksum, Err(CheckError::InvalidChecksum));
        let mut bad_source = release;
        bad_source["assets"][0]["browser_download_url"] =
            json!("https://example.invalid/release.zip");
        let malicious = read_offer(&current, Distribution::Portable, |url, _| {
            assert_eq!(url, RELEASE_API);
            Ok(bad_source.to_string().into_bytes())
        });
        assert_eq!(malicious, Err(CheckError::InvalidRelease));
    }
}
