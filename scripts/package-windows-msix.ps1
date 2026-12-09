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
    [Parameter(Mandatory, ParameterSetName = 'Seal')] [string] $PreparedPackage,
    [Parameter(Mandatory, ParameterSetName = 'Seal')] [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ApprovedPreparedPackageSha256,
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

function Confirm-NewLocalOutputDirectory([string] $Path) {
    if ($Path -notmatch '^[A-Za-z]:[\\/]') {
        throw 'Choose an absolute Windows path on a local drive for MSIX output.'
    }
    $fullPath = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($Path))
    $root = [IO.Path]::GetPathRoot($fullPath)
    $drive = [IO.DriveInfo]::new($root)
    if ($fullPath -eq $root -or $drive.DriveType -notin 'Fixed', 'Removable') {
        throw 'Choose a new directory on a local volume for MSIX output.'
    }
    # A substituted drive can report Fixed even though it aliases an arbitrary directory.
    if (!('Texzi.Msix.NativePaths' -as [type])) {
        Add-Type -Namespace Texzi.Msix -Name NativePaths -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern uint QueryDosDevice(string name, System.Text.StringBuilder target, int capacity);

[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, SetLastError = true)]
public static extern bool CreateDirectory(string path, System.IntPtr securityAttributes);

[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, SetLastError = true)]
public static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFile(string path, uint access, uint share,
    System.IntPtr securityAttributes, uint creation, uint flags, System.IntPtr template);
'@
    }
    $device = [Text.StringBuilder]::new(32768)
    if (![Texzi.Msix.NativePaths]::QueryDosDevice($root.Substring(0, 2), $device, $device.Capacity) -or
        !$device.ToString().StartsWith('\Device\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Choose a directly mounted local drive for MSIX output.'
    }

    $current = $root
    foreach ($segment in $fullPath.Substring($root.Length).Split('\')) {
        if ($segment.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0 -or
            $segment.TrimEnd(' ', '.') -cne $segment) {
            throw 'Use a literal Windows directory name for MSIX output.'
        }
        $current = [IO.Path]::Combine($current, $segment)
        try {
            $attributes = [IO.File]::GetAttributes($current)
        } catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] {
            continue
        }
        if ($attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "MSIX output must not pass through a reparse point: $current"
        }
        if (!($attributes -band [IO.FileAttributes]::Directory)) {
            throw "MSIX output ancestor is not a directory: $current"
        }
        if ($current -eq $fullPath) { throw 'Choose a new MSIX output directory.' }
    }
    $fullPath
}

function New-LocalOutputDirectory([string] $Path, [Collections.Generic.List[Microsoft.Win32.SafeHandles.SafeFileHandle]] $Handles) {
    $fullPath = Confirm-NewLocalOutputDirectory $Path
    $root = [IO.Path]::GetPathRoot($fullPath)
    $current = $root
    foreach ($segment in $fullPath.Substring($root.Length).Split('\')) {
        $current = [IO.Path]::Combine($current, $segment)
        if (![Texzi.Msix.NativePaths]::CreateDirectory($current, [IntPtr]::Zero)) {
            $errorCode = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
            if ($errorCode -ne 183 -or $current -eq $fullPath) {
                throw "Could not create MSIX output directory $current (Windows error $errorCode)."
            }
        }
        # Pin each directory without write/delete sharing. Open the entry itself before checking its attributes.
        $listDirectoryAndReadAttributes = 0x81
        $backupSemanticsAndOpenReparsePoint = 0x02200000
        $handle = [Texzi.Msix.NativePaths]::CreateFile($current, $listDirectoryAndReadAttributes, 1,
            [IntPtr]::Zero, 3, $backupSemanticsAndOpenReparsePoint, [IntPtr]::Zero)
        if ($handle.IsInvalid) {
            $errorCode = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
            $handle.Dispose()
            throw "Could not pin MSIX output directory $current (Windows error $errorCode)."
        }
        $Handles.Add($handle)
        $attributes = [IO.File]::GetAttributes($current)
        if (($attributes -band [IO.FileAttributes]::ReparsePoint) -or !($attributes -band [IO.FileAttributes]::Directory)) {
            throw "MSIX output must use ordinary directories: $current"
        }
    }
}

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
        $hashes.Add($name, (Get-PackageEntrySha256 $entry))
    }
    return ,$hashes
}

function Get-PackageEntrySha256([IO.Compression.ZipArchiveEntry] $Entry) {
    $stream = $Entry.Open()
    try { [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) }
    finally { $stream.Dispose() }
}

function Confirm-MsixPayload {
    param(
        [IO.Stream] $PackageStream,
        [xml] $ExpectedManifest,
        [Collections.IDictionary] $ExpectedLogoHashes,
        [switch] $Unsigned
    )
    $archive = [IO.Compression.ZipArchive]::new($PackageStream, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        [xml] $manifest = Read-CandidateEntry $archive 'AppxManifest.xml'
        if ($manifest.Package.Identity.ProcessorArchitecture -cne 'x64' -or
            $manifest.Package.Identity.Version -cne $appxVersion) {
            throw 'The MSIX architecture or version does not match the approved release.'
        }
        if ($manifest.DocumentElement.OuterXml -cne $ExpectedManifest.DocumentElement.OuterXml) {
            throw 'The MSIX manifest does not match the supplied Windows package identity and application.'
        }
        if ($Unsigned -and ($archive.Entries.FullName -contains 'AppxSignature.p7x')) {
            throw 'The approved preparation must be the unsigned MSIX.'
        }
        $logoHashes = [ordered]@{}
        foreach ($name in $logoFiles.Keys) {
            $logoHashes[$name] = Get-PackageEntrySha256 (Get-CandidateEntry $archive $name)
            if ($ExpectedLogoHashes -and $logoHashes[$name] -cne $ExpectedLogoHashes[$name]) {
                throw "The MSIX logo does not match the approved preparation at $name."
            }
        }
        $hashes = Get-PayloadHashes $archive -Msix
        if ($hashes.Count -ne $candidatePayload.Count) {
            throw 'The MSIX file set does not match the approved ZIP payload.'
        }
        foreach ($name in $candidatePayload.Keys) {
            if (!$hashes.ContainsKey($name) -or $hashes[$name] -cne $candidatePayload[$name]) {
                throw "The MSIX payload differs from the approved ZIP at $name."
            }
        }
        $logoHashes
    } finally { $archive.Dispose() }
}

function Read-UnsignedMsix([IO.Stream] $PackageStream, [xml] $ExpectedManifest, [string] $ApprovedHash) {
    $PackageStream.Position = 0
    $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($PackageStream))
    if ($ApprovedHash -and $hash -ne $ApprovedHash) {
        throw 'The prepared MSIX SHA-256 does not match the approved preparation.'
    }
    $PackageStream.Position = 0
    [pscustomobject]@{
        Sha256 = $hash
        LogoSha256 = Confirm-MsixPayload $PackageStream $ExpectedManifest -Unsigned
    }
}

function Confirm-MsixSigner([string] $PackagePath, [IO.Stream] $PackageStream) {
    $PackageStream.Position = 0
    $archive = [IO.Compression.ZipArchive]::new($PackageStream, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        $manifestHash = Get-PackageEntrySha256 (Get-CandidateEntry $archive 'AppxManifest.xml')
        $signer = Read-MsixSigningIdentity $archive
    } finally { $archive.Dispose() }
    if ($signer.SignerSha256 -ne $ApprovedSignerSha256 -or $signer.Subject -cne $Publisher) {
        throw 'The MSIX signing certificate does not match the approved SHA-256 and publisher.'
    }
    if ($signer.SelfIssued) {
        throw 'A self-issued certificate cannot sign the production MSIX.'
    }
    $signtool = Join-Path $WindowsSdkBinDirectory 'signtool.exe'
    & $signtool verify /pa /all $PackagePath | Out-Host
    [pscustomobject]@{
        ManifestSha256 = $manifestHash
        SignatureSha256 = $signer.SignatureSha256
    }
}

function Write-PackageLogos([string] $PayloadDirectory, [string] $IconPath) {
    Add-Type -AssemblyName System.Drawing.Common
    $null = [IO.Directory]::CreateDirectory((Join-Path $PayloadDirectory 'Assets'))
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
$OutputDirectory = Confirm-NewLocalOutputDirectory $OutputDirectory
$approved = @{
    Directory = $CandidateDirectory
    Commit = $Commit
    RunId = $RunId
    RunAttempt = $RunAttempt
    ApprovedZipHash = $ApprovedZipHash
}
$candidate = Confirm-WindowsCandidate @approved
$sourceFile = [IO.File]::OpenRead($candidate.ZipPath)
try {
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($sourceFile)) -cne $candidate.ZipSha256) {
        throw 'The approved ZIP changed before its payload could be read.'
    }
    $sourceFile.Position = 0
    $sourceArchive = [IO.Compression.ZipArchive]::new($sourceFile, [IO.Compression.ZipArchiveMode]::Read, $true)
    try {
        $identity = ConvertFrom-StringData (Read-CandidateEntry $sourceArchive 'build-identity.txt')
        if ($identity.version -cne $appVersion) { throw 'The approved ZIP version does not match the release tag.' }
        $candidatePayload = Get-PayloadHashes $sourceArchive
    } finally { $sourceArchive.Dispose() }
} finally { $sourceFile.Dispose() }

$manifest = New-PackageManifest
$packageNameForRelease = "texzi-$($Commit.Substring(0, 7))-win-x64.msix"
$outputHandles = [Collections.Generic.List[Microsoft.Win32.SafeHandles.SafeFileHandle]]::new()
if (!$releaseMode) {
    try {
        New-LocalOutputDirectory $OutputDirectory $outputHandles
        $payload = Join-Path $OutputDirectory 'payload'
        New-LocalOutputDirectory $payload $outputHandles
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
        $unsigned = Join-Path $OutputDirectory 'unsigned'
        New-LocalOutputDirectory $unsigned $outputHandles
        $staged = Join-Path $unsigned $packageNameForRelease
        $makeappx = Join-Path $WindowsSdkBinDirectory 'makeappx.exe'
        $packLog = Join-Path $OutputDirectory 'makeappx.log'
        & $makeappx pack /d $payload /p $staged /h SHA256 2>&1 | Out-File -LiteralPath $packLog
        $stagedFile = [IO.File]::OpenRead($staged)
        try { $preparation = Read-UnsignedMsix $stagedFile $manifest }
        finally { $stagedFile.Dispose() }
        [pscustomobject]@{
            Mode = 'Unsigned'
            Path = $staged
            Sha256 = $preparation.Sha256
            SourceZipSha256 = $candidate.ZipSha256
            PayloadFiles = $candidatePayload.Count
            LogoSha256 = $preparation.LogoSha256
            Log = $packLog
        }
    } finally {
        foreach ($handle in $outputHandles) { $handle.Dispose() }
    }
    return
}

$PreparedPackage = (Resolve-Path -LiteralPath $PreparedPackage).Path
$preparedFile = [IO.File]::OpenRead($PreparedPackage)
$signedFile = $null
try {
    $preparation = Read-UnsignedMsix $preparedFile $manifest $ApprovedPreparedPackageSha256
    $SignedPackage = (Resolve-Path -LiteralPath $SignedPackage).Path
    $signedFile = [IO.File]::OpenRead($SignedPackage)
    $null = Confirm-MsixPayload $signedFile $manifest -ExpectedLogoHashes $preparation.LogoSha256
    $null = Confirm-MsixSigner $SignedPackage $signedFile
    $signedFile.Position = 0
    $signedHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($signedFile))
    $zipName = Split-Path $candidate.ZipPath -Leaf
    New-LocalOutputDirectory $OutputDirectory $outputHandles
    $copiedZip = Join-Path $OutputDirectory $zipName
    $copiedMsix = Join-Path $OutputDirectory $packageNameForRelease
    [IO.File]::Copy($candidate.ZipPath, $copiedZip)
    $signedFile.Position = 0
    $outputMsix = [IO.File]::Open($copiedMsix, [IO.FileMode]::CreateNew)
    try { $signedFile.CopyTo($outputMsix) }
    finally { $outputMsix.Dispose() }
    if ((Get-FileHash -LiteralPath $copiedZip).Hash -cne $candidate.ZipSha256) {
        throw 'Release files changed during copy. The release checksums were not written.'
    }
    $outputMsix = [IO.File]::OpenRead($copiedMsix)
    try {
        if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($outputMsix)) -cne $signedHash) {
            throw 'The signed MSIX changed during copy.'
        }
        $outputMsix.Position = 0
        $null = Confirm-MsixPayload $outputMsix $manifest -ExpectedLogoHashes $preparation.LogoSha256
        $signedMetadata = Confirm-MsixSigner $copiedMsix $outputMsix
    } finally { $outputMsix.Dispose() }
    $checksumPath = Join-Path $OutputDirectory 'SHA256SUMS.txt'
    $checksum = [IO.File]::Open($checksumPath, [IO.FileMode]::CreateNew)
    try {
        $writer = [IO.StreamWriter]::new($checksum, [Text.Encoding]::ASCII)
        try {
            $writer.WriteLine("$($candidate.ZipSha256)  $zipName")
            $writer.WriteLine("$signedHash  $packageNameForRelease")
        } finally { $writer.Dispose() }
    } finally { $checksum.Dispose() }

    $seal = [ordered]@{
        SchemaVersion = 1
        Commit = $Commit
        RunId = $RunId
        RunAttempt = $RunAttempt
        Tag = $Tag
        Target = $candidate.Target
        ZipName = $zipName
        ZipSha256 = $candidate.ZipSha256
        MsixName = $packageNameForRelease
        MsixSha256 = $signedHash
        ChecksumSha256 = (Get-FileHash -LiteralPath $checksumPath -Algorithm SHA256).Hash
        ManifestSha256 = $signedMetadata.ManifestSha256
        SignatureSha256 = $signedMetadata.SignatureSha256
        SignerSha256 = $ApprovedSignerSha256.ToUpperInvariant()
        PackageName = $PackageName
        Publisher = $Publisher
        ApplicationId = $ApplicationId
    }
    $sealPath = Join-Path $OutputDirectory 'release-seal.json'
    $sealStream = [IO.File]::Open($sealPath, [IO.FileMode]::CreateNew)
    try {
        $sealBytes = [Text.Encoding]::UTF8.GetBytes(($seal | ConvertTo-Json) + "`n")
        $sealStream.Write($sealBytes, 0, $sealBytes.Length)
    } finally { $sealStream.Dispose() }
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
        PreparedPackageSha256 = $preparation.Sha256
        LogoSha256 = $preparation.LogoSha256
        Seal = $sealPath
        SealSha256 = (Get-FileHash -LiteralPath $sealPath -Algorithm SHA256).Hash
    }
} finally {
    if ($signedFile) { $signedFile.Dispose() }
    $preparedFile.Dispose()
    foreach ($handle in $outputHandles) { $handle.Dispose() }
}
