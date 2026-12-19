[CmdletBinding(DefaultParameterSetName = 'Portable')]
param(
    [Parameter(Mandatory)] [ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$')]
    [string] $Tag,
    [Parameter(Mandatory)] [ValidatePattern('^[1-9][0-9]*$')] [string] $RunId,
    [Parameter(Mandatory)] [ValidatePattern('^[1-9][0-9]*$')] [string] $RunAttempt,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-f]{64}$')] [string] $ApprovedZipHash,
    [Parameter(Mandatory, ParameterSetName = 'Installed')] [string] $SealedDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Installed')] [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ApprovedSealSha256,
    [Parameter(Mandatory, ParameterSetName = 'Installed')] [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ApprovedMsixSha256,
    [Parameter(Mandatory, ParameterSetName = 'Installed')] [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ApprovedSignerSha256,
    [switch] $VerifyOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest

. "$PSScriptRoot/windows-package.ps1"

$msixIdentityPrefixes = @('- MSIX SHA-256:', '- MSIX seal SHA-256:', '- MSIX signer SHA-256:')

function Copy-SealedReleaseFile([string] $Source, [string] $Destination) {
    $inputFile = [IO.File]::OpenRead($Source)
    try {
        $outputFile = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew)
        try { $inputFile.CopyTo($outputFile) }
        finally { $outputFile.Dispose() }
    } finally { $inputFile.Dispose() }
}

function Read-ApprovedSeal([string] $Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)) -ne $ApprovedSealSha256) {
        throw 'The MSIX seal SHA-256 does not match the independently approved seal.'
    }
    $document = [Text.Json.JsonDocument]::Parse([Text.UTF8Encoding]::new($false, $true).GetString($bytes))
    try {
        $values = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
        foreach ($property in $document.RootElement.EnumerateObject()) {
            $value = if ($property.Name -ceq 'SchemaVersion') { $property.Value.GetInt32().ToString() }
                else { $property.Value.GetString() }
            if ([string]::IsNullOrWhiteSpace($value) -or !$values.TryAdd($property.Name, $value)) {
                throw "The MSIX seal must contain one nonempty value for $($property.Name)."
            }
        }
        return ,$values
    } finally { $document.Dispose() }
}

function Confirm-SealedMsixManifest([string] $Path, [Collections.Generic.Dictionary[string,string]] $Seal) {
    $file = [IO.File]::OpenRead($Path)
    $archive = $null
    try {
        if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($file)) -ne $ApprovedMsixSha256) {
            throw 'The MSIX SHA-256 does not match the independently approved package.'
        }
        $file.Position = 0
        $archive = [IO.Compression.ZipArchive]::new($file, [IO.Compression.ZipArchiveMode]::Read, $true)
        $entry = Get-CandidateEntry $archive 'AppxManifest.xml'
        $manifest = $entry.Open()
        try {
            if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($manifest)) -ne $Seal['ManifestSha256']) {
                throw 'The MSIX manifest does not match the approved seal.'
            }
        } finally { $manifest.Dispose() }
        $manifest = [Xml.XmlDocument]::new()
        $manifest.XmlResolver = $null
        $manifest.LoadXml((Read-CandidateEntry $archive 'AppxManifest.xml'))
        $namespaces = [Xml.XmlNamespaceManager]::new($manifest.NameTable)
        $namespaces.AddNamespace('appx', 'http://schemas.microsoft.com/appx/manifest/foundation/windows10')
        $identity = $manifest.SelectNodes('/appx:Package/appx:Identity', $namespaces)
        $application = $manifest.SelectNodes('/appx:Package/appx:Applications/appx:Application', $namespaces)
        if ($identity.Count -ne 1 -or $application.Count -ne 1 -or
            $identity[0].GetAttribute('Name') -cne $Seal['PackageName'] -or
            $identity[0].GetAttribute('Publisher') -cne $Seal['Publisher'] -or
            $identity[0].GetAttribute('ProcessorArchitecture') -cne 'x64' -or
            $identity[0].GetAttribute('Version') -cne ($Tag.Substring(1) + '.0') -or
            $application[0].GetAttribute('Id') -cne $Seal['ApplicationId'] -or
            $application[0].GetAttribute('Executable') -cne 'texzi-app.exe' -or
            $application[0].GetAttribute('EntryPoint') -cne 'Windows.FullTrustApplication') {
            throw 'The MSIX manifest identity, x64 release version or Texzi application does not match the approval.'
        }
        $signer = Read-MsixSigningIdentity $archive
        if ($signer.SignatureSha256 -cne $Seal['SignatureSha256']) {
            throw 'The MSIX signature envelope does not match the approved seal.'
        }
        if ($signer.SignerSha256 -ne $ApprovedSignerSha256 -or $signer.Subject -cne $Seal['Publisher']) {
            throw 'The actual MSIX signing certificate does not match the approved SHA-256 and publisher.'
        }
    } finally {
        if ($archive) { $archive.Dispose() }
        $file.Dispose()
    }
}

function Confirm-SealedReleaseAssets([psobject] $Candidate, [string] $Commit, [string] $Destination) {
    $zipName = Split-Path $Candidate.ZipPath -Leaf
    $msixName = "texzi-$($Commit.Substring(0, 7))-win-x64.msix"
    if ($SealedDirectory -notmatch '^[A-Za-z]:[\\/]') {
        throw 'Use an absolute local directory produced by MSIX Seal.'
    }
    $sourcePath = [IO.Path]::GetFullPath($SealedDirectory)
    $volume = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($sourcePath))
    if ($volume.DriveType -notin 'Fixed', 'Removable') {
        throw 'Use a local volume for the sealed release directory.'
    }
    $source = Get-Item -LiteralPath $sourcePath
    if (!$source.PSIsContainer -or $source.PSProvider.Name -ne 'FileSystem') {
        throw 'Use the local directory produced by MSIX Seal.'
    }
    for ($directory = $source; $directory; $directory = $directory.Parent) {
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'The sealed release directory must not pass through a reparse point.'
        }
    }
    $expected = @($zipName, $msixName, 'SHA256SUMS.txt', 'release-seal.json')
    $entries = @(Get-ChildItem -LiteralPath $source.FullName -Force)
    if ($entries.Count -ne $expected.Count -or
        @($entries | Where-Object {
            $_.Name -cnotin $expected -or $_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint)
        }).Count) {
        throw 'The sealed directory must contain only the approved ZIP, MSIX, checksum and seal receipt.'
    }
    $approvedZip = [IO.File]::OpenRead((Join-Path $source.FullName $zipName))
    try {
        if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($approvedZip)) -ne $Candidate.ZipSha256) {
            throw 'The sealed portable ZIP differs from the approved Windows CI ZIP.'
        }
    } finally { $approvedZip.Dispose() }
    $archive = [IO.Compression.ZipFile]::OpenRead($Candidate.ZipPath)
    try {
        $build = ConvertFrom-StringData (Read-CandidateEntry $archive 'build-identity.txt')
        if ($build['version'] -cne $Tag.Substring(1)) {
            throw 'The approved Windows CI ZIP version does not match the MSIX release tag.'
        }
    } finally { $archive.Dispose() }

    $null = [IO.Directory]::CreateDirectory($Destination)
    foreach ($name in @('release-seal.json', 'SHA256SUMS.txt', $msixName)) {
        Copy-SealedReleaseFile (Join-Path $source.FullName $name) (Join-Path $Destination $name)
    }
    $sealPath = Join-Path $Destination 'release-seal.json'
    $seal = Read-ApprovedSeal $sealPath
    $sealIdentity = [ordered]@{
        SchemaVersion = '1'
        Commit = $Commit
        RunId = $RunId
        RunAttempt = $RunAttempt
        Tag = $Tag
        Target = $Candidate.Target
        ZipName = $zipName
        ZipSha256 = $Candidate.ZipSha256
        MsixName = $msixName
        MsixSha256 = $ApprovedMsixSha256.ToUpperInvariant()
        SignerSha256 = $ApprovedSignerSha256.ToUpperInvariant()
    }
    foreach ($key in $sealIdentity.Keys) {
        if ($seal[$key] -cne $sealIdentity[$key]) {
            throw "The approved MSIX seal does not match the release input for $key."
        }
    }
    $additionalFields = @('ChecksumSha256', 'ManifestSha256', 'SignatureSha256', 'PackageName', 'Publisher', 'ApplicationId')
    if ($seal.Count -ne ($sealIdentity.Count + $additionalFields.Count) -or
        $seal['ChecksumSha256'] -cnotmatch '^[0-9A-F]{64}$' -or
        $seal['ManifestSha256'] -cnotmatch '^[0-9A-F]{64}$' -or
        $seal['SignatureSha256'] -cnotmatch '^[0-9A-F]{64}$' -or
        $seal['PackageName'] -notmatch '^[A-Za-z0-9.-]{3,50}$' -or
        !$seal['Publisher'] -or $seal['ApplicationId'] -notmatch '^[A-Za-z][A-Za-z0-9]{0,63}$' -or
        $seal['PackageName'] -eq 'Texzi.UpdateLab' -or $seal['Publisher'] -eq 'CN=Texzi Update Lab') {
        throw 'The MSIX seal must carry one production publisher, package identity and application.'
    }
    $msixPath = Join-Path $Destination $msixName
    Confirm-SealedMsixManifest $msixPath $seal
    $checksumPath = Join-Path $Destination 'SHA256SUMS.txt'
    $checksumBytes = [IO.File]::ReadAllBytes($checksumPath)
    $listed = [Text.Encoding]::ASCII.GetString($checksumBytes) -replace '\r\n', "`n"
    $checksum = "$($Candidate.ZipSha256)  $zipName`n$($seal['MsixSha256'])  $msixName`n"
    if ($listed -cne $checksum -or
        [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($checksumBytes)) -cne $seal['ChecksumSha256']) {
        throw 'The sealed checksum must list the exact approved ZIP and MSIX in two lines.'
    }
    [pscustomobject]@{
        MsixPath = $msixPath
        ChecksumPath = $checksumPath
        ChecksumSha256 = $seal['ChecksumSha256']
        IdentityLines = @(
            "- MSIX SHA-256: $($seal['MsixSha256'])"
            "- MSIX seal SHA-256: $($ApprovedSealSha256.ToUpperInvariant())"
            "- MSIX signer SHA-256: $($seal['SignerSha256'])"
        )
    }
}

function Get-VersionRelease {
    param([string] $Repository, [string] $Tag)

    $query = '.[] | select(.tag_name == "{0}") | {{id, draft, prerelease, html_url, body}}' -f $Tag
    $matches = @(gh api "repos/$Repository/releases?per_page=100" --paginate --jq $query |
        ForEach-Object { ConvertFrom-Json -InputObject $_ })
    if ($matches.Count -gt 1) { throw "More than one Release uses tag $Tag." }
    $matches | Select-Object -First 1
}

function Get-MissingReleaseAssets {
    param(
        [string] $Repository,
        [psobject] $Release,
        [bool] $Prerelease,
        [string[]] $Paths,
        [string[]] $IdentityLines,
        [bool] $IncludeMsix
    )

    if (!$Release.draft -or $Release.prerelease -ne $Prerelease) {
        throw 'An existing Release must be an unpublished draft with the expected prerelease status.'
    }
    $bodyLines = ($Release.body -split '\r?\n').Trim()
    if (!$IncludeMsix -and @($bodyLines | Where-Object { (($_ -split ':', 2)[0] + ':') -in $msixIdentityPrefixes }).Count) {
        throw 'The existing draft expects the approved MSIX. Retry with the sealed release inputs.'
    }
    foreach ($line in $IdentityLines) {
        $prefix = ($line -split ':', 2)[0] + ':'
        $found = @($bodyLines | Where-Object { $_.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) })
        if ($found.Count -ne 1 -or $found[0] -ne $line) {
            throw "Existing draft notes do not match the approved build identity for $prefix"
        }
    }

    $endpoint = "repos/$Repository/releases/$($Release.id)/assets?per_page=100"
    $assets = @(gh api $endpoint --paginate --jq '.[] | {name, digest, state}' |
        ForEach-Object { ConvertFrom-Json -InputObject $_ })
    $expectedNames = @($Paths | ForEach-Object { Split-Path $_ -Leaf })
    $unexpected = @($assets | Where-Object { $_.name -cnotin $expectedNames })
    if ($unexpected.Count) {
        throw "Existing draft has assets outside the approved package: $($unexpected.name -join ', '). They were preserved."
    }
    foreach ($path in $Paths) {
        $name = Split-Path $path -Leaf
        $matching = @($assets | Where-Object Name -EQ $name)
        if ($matching.Count -eq 0) {
            $path
            continue
        }
        $expectedDigest = 'sha256:' + (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        if ($matching.Count -ne 1 -or $matching[0].name -cne $name -or
            $matching[0].state -ne 'uploaded' -or $matching[0].digest -ne $expectedDigest) {
            throw "Existing draft asset $name has an unverified or mismatched SHA-256. It was preserved."
        }
    }
}

if ($env:GITHUB_REF -ne 'refs/heads/main' -or !$env:GITHUB_REPOSITORY -or
    $env:GITHUB_SHA -notmatch '^[0-9a-f]{40}$') {
    throw 'Run this workflow from main.'
}
$repository = $env:GITHUB_REPOSITORY
$includeMsix = $PSCmdlet.ParameterSetName -eq 'Installed'
if ($includeMsix -and ($Tag -notmatch '^v(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$' -or
    @($Tag.Substring(1).Split('.') | Where-Object { [int]$_ -gt [uint16]::MaxValue }).Count)) {
    throw 'The MSIX requires a stable version tag that fits the Windows package version.'
}
$run = gh api "repos/$repository/actions/runs/$RunId/attempts/$RunAttempt" | ConvertFrom-Json
if ($run.path -ne '.github/workflows/windows-ci.yml' -or $run.event -ne 'push' -or
    $run.head_branch -ne 'main' -or $run.conclusion -ne 'success' -or
    $run.head_repository.full_name -ne $repository -or $run.head_sha -notmatch '^[0-9a-f]{40}$') {
    throw 'The selected run attempt must be a successful Windows CI push build from main.'
}
$commit = $run.head_sha

$ref = gh api "repos/$repository/git/ref/tags/$Tag" | ConvertFrom-Json
$tagTarget = $ref.object
while ($tagTarget.type -eq 'tag') {
    $tagTarget = (gh api "repos/$repository/git/tags/$($tagTarget.sha)" | ConvertFrom-Json).object
}
if ($tagTarget.type -ne 'commit' -or $tagTarget.sha -ne $commit) {
    throw 'The existing version tag does not point to the selected CI commit.'
}
$comparison = gh api "repos/$repository/compare/$commit...$env:GITHUB_SHA" | ConvertFrom-Json
if ($comparison.status -notin 'identical', 'ahead' -or $comparison.merge_base_commit.sha -ne $commit) {
    throw 'The selected CI commit is not on main.'
}

$artifact = "texzi-win-x64-$commit-attempt-$RunAttempt"
$download = Join-Path ([IO.Path]::GetTempPath()) ("texzi-release-" + [guid]::NewGuid())
gh run download $RunId --repo $repository --name $artifact --dir $download
$expectedCandidate = @{
    Directory = $download
    Commit = $commit
    RunId = $RunId
    RunAttempt = $RunAttempt
    ApprovedZipHash = $ApprovedZipHash
}
$candidate = Confirm-WindowsCandidate @expectedCandidate
$zip = [IO.Compression.ZipFile]::OpenRead($candidate.ZipPath)
try {
    $buildInfo = ConvertFrom-StringData (Read-CandidateEntry $zip 'build-identity.txt')
    if ("v$($buildInfo.version)" -cne $Tag) {
        throw 'Release tag does not match the approved Windows ZIP version.'
    }
} finally { $zip.Dispose() }
Write-Host "commit=$commit ZIP SHA-256=$($candidate.ZipSha256) GUI SHA-256=$($candidate.ExeSha256) CLI SHA-256=$($candidate.CliExeSha256)"
$installed = if ($includeMsix) {
    Confirm-SealedReleaseAssets $candidate $commit (Join-Path $download 'sealed-release')
}
if ($installed) { Write-Host ($installed.IdentityLines -join [Environment]::NewLine) }
$nativePaths = @()
$nativeApproval = $env:APPROVED_INSTALLER_INPUTS
if ($nativeApproval) {
    if ($includeMsix -or $nativeApproval -notmatch '^[0-9a-f]{64}$') {
        throw 'Expected a unique approved native installer input digest.'
    }
    $inputsDir = Join-Path $download 'installer-inputs'
    $deliveryDir = Join-Path $download 'installer-assets'
    gh run download $RunId --repo $repository --name "texzi-installer-x64-$commit-attempt-$RunAttempt" --dir $inputsDir
    python -B "$PSScriptRoot/windows_installer.py" release --archive $candidate.ZipPath --sha $candidate.ZipSha256 --tag $Tag --out $inputsDir --work $deliveryDir --approval $nativeApproval
    $nativePaths = @(Get-ChildItem -LiteralPath $deliveryDir -File | Sort-Object Name | Select-Object -ExpandProperty FullName)
    $nativeHashes = @($candidate.ZipSha256) + @($nativePaths | ForEach-Object { (Get-FileHash -LiteralPath $_).Hash })
    Write-Host "Verified installer inputs $nativeApproval. Assets: $($nativePaths.Count + 1)"
} elseif ($env:TEXZI_NSH_SIGNATURE) {
    throw 'A detached signature needs approved installer inputs.'
}
if ($VerifyOnly) { return }

$paths = if ($installed) { @($candidate.ZipPath, $installed.MsixPath, $installed.ChecksumPath) }
    elseif ($nativeApproval) { @($candidate.ZipPath) + $nativePaths }
    else { @($candidate.ZipPath, $candidate.ChecksumPath) }
$prerelease = $Tag.Contains('-')
$identityLines = @(
    "- Commit: $commit"
    "- ZIP SHA-256: $($candidate.ZipSha256)"
    "- EXE SHA-256: $($candidate.ExeSha256)"
    "- CLI SHA-256: $($candidate.CliExeSha256)"
    "- Build: $($run.html_url)/attempts/$RunAttempt"
)
if ($installed) { $identityLines += $installed.IdentityLines }
if ($nativeApproval) {
    $identityLines += "- Installer inputs SHA-256: $($nativeApproval.ToUpperInvariant())"
    foreach ($asset in $nativePaths) {
        $identityLines += "- $([IO.Path]::GetFileName($asset)) SHA-256: $((Get-FileHash -LiteralPath $asset).Hash)"
    }
}
$expectedDraft = @{
    Repository = $repository
    Prerelease = $prerelease
    Paths = $paths
    IdentityLines = $identityLines
    IncludeMsix = $includeMsix
}
$uploadHandles = [Collections.Generic.List[IO.FileStream]]::new()
try {
    if ($installed -or $nativeApproval) {
        $approvedHashes = if ($installed) { @($candidate.ZipSha256, $ApprovedMsixSha256, $installed.ChecksumSha256) }
            else { $nativeHashes }
        for ($i = 0; $i -lt $paths.Count; $i++) {
            $handle = [IO.File]::OpenRead($paths[$i])
            $uploadHandles.Add($handle)
            if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($handle)) -ne $approvedHashes[$i]) {
                throw 'An approved release file changed before upload.'
            }
        }
    }
    $draft = Get-VersionRelease -Repository $repository -Tag $Tag
    if ($draft) {
        $missing = @(Get-MissingReleaseAssets @expectedDraft -Release $draft)
        if ($missing.Count) {
            gh release upload $Tag @missing --repo $repository
        }
    } else {
        $notes = @('Windows x64 便携版。解压后双击 texzi-app.exe，或在 PowerShell 中运行 texzi.exe。')
        if ($installed) { $notes += '另附已验封的 Windows x64 MSIX 安装包。' }
        if ($nativeApproval) {
            $notes += 'Windows x64 安装版仅为当前用户安装，未做 Windows 代码签名，系统可能提示。请保持系统防护开启。'
            if ($env:TEXZI_NSH_SIGNATURE) {
                $notes += '安装版使用独立签名的 NSH 清单和更新包，校验后由你选择是否重启。便携版仅手动更新。'
            } else {
                $notes += '本次安装版未配置清单公钥，请从官方发布页手动下载升级。SHA-256 仅用于校验完整性。'
            }
        }
        $notes += @('') + $identityLines
        $release = @('release', 'create', $Tag) + $paths + @(
            '--repo', $repository, '--verify-tag', '--draft', '--latest=false',
            '--title', "texzi $Tag", '--notes', ($notes -join [Environment]::NewLine)
        )
        if ($prerelease) { $release += '--prerelease' }
        gh @release
    }

    $draft = Get-VersionRelease -Repository $repository -Tag $Tag
    if (!$draft) { throw "The Release draft for $Tag could not be read back." }
    $missing = @(Get-MissingReleaseAssets @expectedDraft -Release $draft)
    if ($missing.Count) { throw 'The Release draft still lacks verified assets. Retry with the same run and hash.' }
    Write-Host "Verified draft: $($draft.html_url)"
} finally {
    foreach ($handle in $uploadHandles) { $handle.Dispose() }
}
