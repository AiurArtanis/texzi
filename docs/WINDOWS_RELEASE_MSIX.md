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
$sealed = ./scripts/package-windows-msix.ps1 @package @signing
```

The script checks the signer, Windows signature policy, approved manifest and every original ZIP payload file. It reads the approved SHA-256 and all three logo hashes from the same open unsigned MSIX. The release directory contains the approved portable ZIP, `texzi-<commit7>-win-x64.msix`, and a single `SHA256SUMS.txt` naming both packages. The first checksum line is the existing ZIP line. A successful Seal also writes `release-seal.json`, which binds the packages, checksum, manifest, signing leaf and signature envelope to the exact CI build.

## Verify and prepare the draft

Check the exact staged MSIX in the installed update acceptance environment. Obtain approval for the Seal receipt hash, the sealed MSIX hash and the signing leaf fingerprint through that independent acceptance. Use the approved values in the release context that already verifies the main checkout, source CI run and attempt, tag and ZIP.

```powershell
$release = @{
    Tag = $releaseTag
    RunId = $mainRunId
    RunAttempt = $mainRunAttempt
    ApprovedZipHash = $approvedZipSha256
    SealedDirectory = $sealedReleaseDirectory
    ApprovedSealSha256 = $approvedSealReceiptSha256
    ApprovedMsixSha256 = $approvedMsixSha256
    ApprovedSignerSha256 = $approvedSigningLeafSha256
}
./scripts/draft-windows-release.ps1 @release -VerifyOnly
```

The draft command verifies the CMS signature from the approved MSIX and compares the embedded signing leaf's DER SHA-256 and subject with the approval. Seal remains responsible for checking Windows package trust policy.

In the authorized draft step, run the command with the same approved values and omit `-VerifyOnly`. The draft receives the approved CI ZIP, verified installer and one two-line checksum. Retain `release-seal.json` with the local acceptance evidence. An existing unpublished draft may be resumed with the same inputs if its identity notes and existing assets agree with the approval.

The existing GitHub dispatch continues to verify and draft the portable ZIP and its checksum. Using the optional installer mode in a hosted job requires a maintainer-approved way to supply the sealed directory and approval values.

## Offline draft checks

Run `pwsh -NoProfile -NonInteractive -File scripts/test-windows-release-assets.ps1` for the local release transport fixtures. They exercise the release entry point against an in-process `gh` mock, synthetic approval files and CMS signatures made with disposable in-process keys. Production package signing and Windows installation remain separate acceptance steps.
