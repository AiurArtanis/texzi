#Requires -Version 7.4
[CmdletBinding(DefaultParameterSetName = 'Prepare')]
param(
    [Parameter(Mandatory)] [string] $CandidateDirectory,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-f]{40}$')] [string] $Commit,
    [Parameter(Mandatory)] [ValidatePattern('^[1-9][0-9]*$')] [string] $RunId,
    [Parameter(Mandatory)] [ValidatePattern('^[1-9][0-9]*$')] [string] $RunAttempt,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-f]{64}$')] [string] $ApprovedZipHash,
    [Parameter(Mandatory)] [ValidatePattern('^v(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$')]
    [string] $Tag,
    [Parameter(Mandatory)] [ValidatePattern('^[A-Za-z0-9.-]{3,50}$')] [string] $PackageName,
    [Parameter(Mandatory)] [string] $Publisher,
    [Parameter(Mandatory)] [string] $PublisherDisplayName,
    [Parameter(Mandatory)] [ValidatePattern('^[A-Za-z][A-Za-z0-9]{0,63}$')] [string] $ApplicationId,
    [Parameter(Mandatory)] [version] $MinimumWindowsVersion,
    [Parameter(Mandatory)] [version] $MaximumTestedWindowsVersion,
    [Parameter(Mandatory)] [string] $WindowsSdkBinDirectory,
    [Parameter(Mandatory)] [string] $OutputDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Seal')] [string] $SignedPackage,
    [Parameter(Mandatory, ParameterSetName = 'Seal')] [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ApprovedSignerSha256
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest
. "$PSScriptRoot/windows-package.ps1"

$logoFiles = [ordered]@{
    'Assets/icon44.png' = 44
    'Assets/icon50.png' = 50
    'Assets/icon150.png' = 150
}
$extraFiles = @('AppxManifest.xml', 'AppxBlockMap.xml', 'AppxSignature.p7x', '[Content_Types].xml',
    'AppxMetadata/CodeIntegrity.cat') + @($logoFiles.Keys)

function New-PackageManifest {
    [xml] $manifest = @'
<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
    xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
    xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
    IgnorableNamespaces="uap rescap">
    <Identity ProcessorArchitecture="x64" />
    <Properties>
        <DisplayName>Texzi</DisplayName>
        <PublisherDisplayName />
        <Logo>Assets\icon50.png</Logo>
    </Properties>
    <Dependencies>
        <TargetDeviceFamily Name="Windows.Desktop" />
    </Dependencies>
    <Resources>
        <Resource Language="zh-CN" />
        <Resource Language="en-US" />
    </Resources>
    <Applications>
        <Application Executable="texzi-app.exe" EntryPoint="Windows.FullTrustApplication">
            <uap:VisualElements DisplayName="Texzi" Description="Texzi"
                BackgroundColor="transparent" Square150x150Logo="Assets\icon150.png"
                Square44x44Logo="Assets\icon44.png" />
        </Application>
    </Applications>
    <Capabilities>
        <rescap:Capability Name="runFullTrust" />
    </Capabilities>
</Package>
'@
    $manifest.Package.Identity.SetAttribute('Name', $PackageName)
    $manifest.Package.Identity.SetAttribute('Publisher', $Publisher)
    $manifest.Package.Identity.SetAttribute('Version', $appxVersion)
    $manifest.Package.Properties.PublisherDisplayName = $PublisherDisplayName
    $manifest.Package.Dependencies.TargetDeviceFamily.SetAttribute('MinVersion', "$MinimumWindowsVersion")
    $manifest.Package.Dependencies.TargetDeviceFamily.SetAttribute('MaxVersionTested', "$MaximumTestedWindowsVersion")
    $manifest.Package.Applications.Application.SetAttribute('Id', $ApplicationId)
    $manifest
}

function Get-PayloadHashes([IO.Compression.ZipArchive] $Archive, [switch] $Msix) {
    $hashes = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
    $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $Archive.Entries) {
        if ($entry.FullName.EndsWith('/')) { continue }
        $name = if ($Msix) { [Uri]::UnescapeDataString($entry.FullName) } else { $entry.FullName }
        if (!$names.Add($name)) { throw "Duplicate package path $name." }
        if ($name -in $extraFiles) {
            if (!$Msix) { throw "The portable ZIP contains reserved MSIX path $name." }
            continue
        }
        $stream = $entry.Open()
        try { $hashes.Add($name, [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))) }
        finally { $stream.Dispose() }
    }
    return ,$hashes
}

function Confirm-MsixPayload([string] $PackagePath, [xml] $ExpectedManifest) {
    $archive = [IO.Compression.ZipFile]::OpenRead($PackagePath)
    try {
        [xml] $manifest = Read-CandidateEntry $archive 'AppxManifest.xml'
        if ($manifest.Package.Identity.ProcessorArchitecture -cne 'x64' -or
            $manifest.Package.Identity.Version -cne $appxVersion) {
            throw 'The MSIX architecture or version does not match the approved release.'
        }
        if ($manifest.DocumentElement.OuterXml -cne $ExpectedManifest.DocumentElement.OuterXml) {
            throw 'The MSIX manifest does not match the supplied Windows package identity and application.'
        }
        foreach ($name in $logoFiles.Keys) { $null = Get-CandidateEntry $archive $name }
        $hashes = Get-PayloadHashes $archive -Msix
        if ($hashes.Count -ne $candidatePayload.Count) {
            throw 'The MSIX file set does not match the approved ZIP payload.'
        }
        foreach ($name in $candidatePayload.Keys) {
            if (!$hashes.ContainsKey($name) -or $hashes[$name] -cne $candidatePayload[$name]) {
                throw "The MSIX payload differs from the approved ZIP at $name."
            }
        }
    } finally { $archive.Dispose() }
}

function Confirm-MsixSigner([string] $PackagePath) {
    Add-Type -AssemblyName System.Security.Cryptography.Pkcs
    $archive = [IO.Compression.ZipFile]::OpenRead($PackagePath)
    try {
        $signature = (Get-CandidateEntry $archive 'AppxSignature.p7x').Open()
        try {
            $bytes = [IO.MemoryStream]::new()
            try {
                $signature.CopyTo($bytes)
                $raw = $bytes.ToArray()
            } finally { $bytes.Dispose() }
        } finally { $signature.Dispose() }
    } finally { $archive.Dispose() }
    if ($raw.Length -le 4 -or [Text.Encoding]::ASCII.GetString($raw, 0, 4) -cne 'PKCX') {
        throw 'Invalid MSIX signature envelope.'
    }
    $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
    $cms.Decode($raw[4..($raw.Length - 1)])
    if ($cms.SignerInfos.Count -ne 1 -or !$cms.SignerInfos[0].Certificate) {
        throw 'The MSIX must carry a single identifiable signing certificate.'
    }
    $certificate = $cms.SignerInfos[0].Certificate
    $fingerprint = $certificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256)
    if ($fingerprint -ne $ApprovedSignerSha256 -or $certificate.Subject -cne $Publisher) {
        throw 'The MSIX signing certificate does not match the approved SHA-256 and publisher.'
    }
    if ([Convert]::ToHexString($certificate.SubjectName.RawData) -ceq
        [Convert]::ToHexString($certificate.IssuerName.RawData)) {
        throw 'A self-issued certificate cannot sign the production MSIX.'
    }
    $signtool = Join-Path $WindowsSdkBinDirectory 'signtool.exe'
    & $signtool verify /pa /all $PackagePath | Out-Host
}

function Write-PackageLogos([string] $PayloadDirectory, [string] $IconPath) {
    Add-Type -AssemblyName System.Drawing.Common
    $null = New-Item -ItemType Directory -Path (Join-Path $PayloadDirectory 'Assets')
    $icon = [Drawing.Icon]::new($IconPath, 256, 256)
    try {
        $source = $icon.ToBitmap()
        try {
            foreach ($name in $logoFiles.Keys) {
                $side = $logoFiles[$name]
                $bitmap = [Drawing.Bitmap]::new($side, $side)
                try {
                    $graphics = [Drawing.Graphics]::FromImage($bitmap)
                    try {
                        $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                        $graphics.DrawImage($source, 0, 0, $side, $side)
                    } finally { $graphics.Dispose() }
                    $bitmap.Save((Join-Path $PayloadDirectory $name), [Drawing.Imaging.ImageFormat]::Png)
                } finally { $bitmap.Dispose() }
            }
        } finally { $source.Dispose() }
    } finally { $icon.Dispose() }
}

$appVersion = $Tag.Substring(1)
$appxVersion = "$appVersion.0"
$Commit = $Commit.ToLowerInvariant()
$versionParts = @($appVersion.Split('.') | ForEach-Object { [int]$_ })
if ($versionParts.Where({ $_ -gt [uint16]::MaxValue })) {
    throw 'Release version components must fit the Windows package version.'
}
if ($MinimumWindowsVersion.Major -ne 10 -or $MinimumWindowsVersion.Revision -lt 0 -or
    $MaximumTestedWindowsVersion.Major -ne 10 -or $MaximumTestedWindowsVersion.Revision -lt 0 -or
    $MaximumTestedWindowsVersion -lt $MinimumWindowsVersion) {
    throw 'Supply four-part Windows Desktop versions in increasing order.'
}
if (![OperatingSystem]::IsWindows()) { throw 'MSIX packaging requires Windows.' }
$releaseMode = $PSCmdlet.ParameterSetName -eq 'Seal'
if ($releaseMode -and ($PackageName -eq 'Texzi.UpdateLab' -or $Publisher -eq 'CN=Texzi Update Lab')) {
    throw 'The Texzi Update Lab identity cannot be sealed for release.'
}
$OutputDirectory = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Choose a new MSIX output directory.' }
$approved = @{
    Directory = $CandidateDirectory
    Commit = $Commit
    RunId = $RunId
    RunAttempt = $RunAttempt
    ApprovedZipHash = $ApprovedZipHash
}
$candidate = Confirm-WindowsCandidate @approved
$sourceArchive = [IO.Compression.ZipFile]::OpenRead($candidate.ZipPath)
try {
    if ((Get-FileHash -LiteralPath $candidate.ZipPath).Hash -cne $candidate.ZipSha256) {
        throw 'The approved ZIP changed before its payload could be read.'
    }
    $identity = ConvertFrom-StringData (Read-CandidateEntry $sourceArchive 'build-identity.txt')
    if ($identity.version -cne $appVersion) { throw 'The approved ZIP version does not match the release tag.' }
    $candidatePayload = Get-PayloadHashes $sourceArchive
} finally { $sourceArchive.Dispose() }

$manifest = New-PackageManifest
$packageNameForRelease = "texzi-$($Commit.Substring(0, 7))-win-x64.msix"
if (!$releaseMode) {
    $null = New-Item -ItemType Directory -Path $OutputDirectory
    $payload = Join-Path $OutputDirectory 'payload'
    [IO.Compression.ZipFile]::ExtractToDirectory($candidate.ZipPath, $payload)
    $icon = Join-Path $OutputDirectory 'app.ico'
    $repo = Split-Path $PSScriptRoot -Parent
    git -C $repo show ('{0}:crates/texzi-app/assets/app.ico' -f $Commit) > $icon
    $verifyPe = @(
        '--exe', (Join-Path $payload 'texzi-app.exe'), '--cli-exe', (Join-Path $payload 'texzi.exe'),
        '--ico', $icon, '--report', (Join-Path $OutputDirectory 'windows-identity.json')
    )
    python "$PSScriptRoot/verify-windows-identity.py" @verifyPe | Out-Host
    Write-PackageLogos $payload $icon
    $manifest.Save((Join-Path $payload 'AppxManifest.xml'))
    $unsigned = (New-Item -ItemType Directory -Path (Join-Path $OutputDirectory 'unsigned')).FullName
    $staged = Join-Path $unsigned $packageNameForRelease
    $makeappx = Join-Path $WindowsSdkBinDirectory 'makeappx.exe'
    $packLog = Join-Path $OutputDirectory 'makeappx.log'
    & $makeappx pack /d $payload /p $staged /h SHA256 *> $packLog
    Confirm-MsixPayload $staged $manifest
    [pscustomobject]@{
        Mode = 'Unsigned'
        Path = $staged
        Sha256 = (Get-FileHash -LiteralPath $staged).Hash
        SourceZipSha256 = $candidate.ZipSha256
        PayloadFiles = $candidatePayload.Count
        Log = $packLog
    }
    return
}

$SignedPackage = (Resolve-Path -LiteralPath $SignedPackage).Path
# Block source replacement while checking, hashing and copying the signed artifact.
$signedFile = [IO.File]::OpenRead($SignedPackage)
try {
    Confirm-MsixPayload $SignedPackage $manifest
    Confirm-MsixSigner $SignedPackage
    $signedHash = (Get-FileHash -LiteralPath $SignedPackage -Algorithm SHA256).Hash
    $zipName = Split-Path $candidate.ZipPath -Leaf
    $null = New-Item -ItemType Directory -Path $OutputDirectory
    $copiedZip = Join-Path $OutputDirectory $zipName
    $copiedMsix = Join-Path $OutputDirectory $packageNameForRelease
    Copy-Item -LiteralPath $candidate.ZipPath -Destination $copiedZip
    Copy-Item -LiteralPath $SignedPackage -Destination $copiedMsix
    if ((Get-FileHash -LiteralPath $copiedZip).Hash -cne $candidate.ZipSha256 -or
        (Get-FileHash -LiteralPath $copiedMsix).Hash -cne $signedHash) {
        throw 'Release files changed during copy. The release checksums were not written.'
    }
    @(
        "$($candidate.ZipSha256)  $zipName"
        "$signedHash  $packageNameForRelease"
    ) | Set-Content -LiteralPath (Join-Path $OutputDirectory 'SHA256SUMS.txt') -Encoding ascii
    [pscustomobject]@{
        Mode = 'Signed'
        Zip = $copiedZip
        Msix = $copiedMsix
        ZipSha256 = $candidate.ZipSha256
        MsixSha256 = $signedHash
        SignerSha256 = $ApprovedSignerSha256.ToUpperInvariant()
        Commit = $Commit
        RunId = $RunId
        RunAttempt = $RunAttempt
        PayloadFiles = $candidatePayload.Count
    }
} finally { $signedFile.Dispose() }
