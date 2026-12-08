# Preparing a signed Windows MSIX

`scripts/package-windows-msix.ps1` adds an optional installer to an already verified Windows x64 release. It uses the approved MSVC ZIP from the successful main build. It carries both executables, the build identity, and the licenses into the installer byte for byte.

## Prepare

Run `scripts/draft-windows-release.ps1 -VerifyOnly` in the release workflow first. Use its exact commit, main push run, attempt and approved ZIP hash. The workspace needs the approved commit's Git object so the script can verify the embedded executable icon and derive the three MSIX logos. Use PowerShell 7.4 or later, the Windows SDK x64 tools, Git and Python.

The maintainer supplies the stable MSIX package name, publisher display name, application ID, minimum supported Windows build and highest tested Windows build. Use the exact subject of the authorized signer for `Publisher`. Keep `PackageName`, `Publisher` and `ApplicationId` stable across installed releases. Microsoft documents the case, order and formatting requirements for the publisher subject. [MSIX signing guide](https://learn.microsoft.com/en-us/windows/msix/package/sign-msix-package-guide)

```powershell
$package = @{
    CandidateDirectory = $mainArtifactDirectory
    Commit = $mainCommit
    RunId = $mainRunId
    RunAttempt = $mainRunAttempt
    ApprovedZipHash = $approvedZipSha256
    Tag = $releaseTag
    PackageName = $approvedPackageName
    Publisher = $approvedPublisherSubject
    PublisherDisplayName = $approvedPublisherDisplayName
    ApplicationId = $approvedApplicationId
    MinimumWindowsVersion = $minimumWindowsVersion
    MaximumTestedWindowsVersion = $maximumTestedWindowsVersion
    WindowsSdkBinDirectory = $windowsSdkX64BinDirectory
}
$prepared = ./scripts/package-windows-msix.ps1 @package -OutputDirectory $newStagingDirectory
```

Use a new private output directory with an absolute path on a directly mounted local drive. Choose ordinary parent directories. Prepare pins the output path and its generated payload and unsigned directories while writing. Keep the original unsigned MSIX and its reported SHA-256 from preparation. Send a copy of that exact package through the maintainer's signing service with SHA-256. Keep private keys and signing credentials in the signing service. Obtain the SHA-256 of the actual signing leaf in DER form through the approved signing process, independently of the input package.

## Verify and seal

```powershell
$signing = @{
    PreparedPackage = $prepared.Path
    ApprovedPreparedPackageSha256 = $prepared.Sha256
    SignedPackage = $signedMsixPath
    ApprovedSignerSha256 = $approvedSigningLeafSha256
    OutputDirectory = $newReleaseDirectory
}
./scripts/package-windows-msix.ps1 @package @signing
```

The script checks the signer, Windows signature policy, approved manifest and every original ZIP payload file. It reads the approved SHA-256 and all three logo hashes from the same open unsigned MSIX. The release directory contains the approved portable ZIP, `texzi-<commit7>-win-x64.msix`, and a single `SHA256SUMS.txt` naming both packages. The first checksum line is the existing ZIP line. Check the staged MSIX in the installed update acceptance environment before promotion.

The existing GitHub draft workflow continues to publish the portable ZIP and its checksum. Enabling a signed installer in that workflow requires the approved signing and release promotion configuration. The approved archive may still be released through the existing ZIP-only path.
