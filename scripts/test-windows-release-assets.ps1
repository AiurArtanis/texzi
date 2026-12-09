#Requires -Version 7.4
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('texzi-release-mock-' + [guid]::NewGuid())
$null = [IO.Directory]::CreateDirectory($testRoot)
$commit = '5bddee15b4ed4567793abae28f095b0fea807a90'
$tag = 'v0.6.0'
$repository = 'fixture/texzi'
$runId = '1234'
$attempt = '2'
$zipName = 'texzi-5bddee1-win-x64.zip'
$msixName = 'texzi-5bddee1-win-x64.msix'
$names = @($zipName, $msixName, 'SHA256SUMS.txt')
$releaseScript = Join-Path $PSScriptRoot 'draft-windows-release.ps1'
$runUrl = "https://example.invalid/$repository/actions/runs/$runId"
$directory = Join-Path $testRoot 'ci-candidate'
$null = [IO.Directory]::CreateDirectory($directory)
$requests = [Collections.Generic.List[object]]::new()
$assets = [Collections.Generic.List[object]]::new()
$results = [Collections.Generic.List[object]]::new()
$mockState = @{ draft = $null; runOverride = @{}; tagOverride = $commit; corruptCiZip = $false }

function Get-Digest([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Get-TextDigest([string] $Text) {
    Get-ByteDigest ([Text.Encoding]::UTF8.GetBytes($Text))
}

function Get-ByteDigest([byte[]] $Bytes) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes))
}

function New-FixtureCms([switch] $SecondSigner, [switch] $OmitLeaf) {
    # Use disposable, in-process RSA keys and untrusted certificates. Nothing registers them.
    Add-Type -AssemblyName System.Security.Cryptography.Pkcs
    $crypto = [Collections.Generic.List[System.IDisposable]]::new()
    try {
        $content = [Text.Encoding]::UTF8.GetBytes('Texzi offline fixture CMS payload')
        $payload = [Security.Cryptography.Pkcs.ContentInfo]::new($content)
        $cms = [Security.Cryptography.Pkcs.SignedCms]::new($payload)
        for ($index = 0; $index -lt (1 + [int]$SecondSigner.IsPresent); $index++) {
            $key = [Security.Cryptography.RSA]::Create(2048)
            $crypto.Add($key)
            $request = [Security.Cryptography.X509Certificates.CertificateRequest]::new(
                'CN=Fixture Publisher', $key,
                [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
            $leaf = $request.CreateSelfSigned([DateTimeOffset]::UtcNow.AddDays(-1), [DateTimeOffset]::UtcNow.AddDays(1))
            $crypto.Add($leaf)
            if ($index -eq 0) { $leafDigest = Get-ByteDigest $leaf.RawData }
            $cmsSigner = [Security.Cryptography.Pkcs.CmsSigner]::new($leaf)
            $cmsSigner.IncludeOption = if ($OmitLeaf) { [Security.Cryptography.X509Certificates.X509IncludeOption]::None }
                else { [Security.Cryptography.X509Certificates.X509IncludeOption]::EndCertOnly }
            $cms.ComputeSignature($cmsSigner, $true)
        }
        [pscustomobject]@{
            SignerSha256 = $leafDigest
            Content = $content
            Envelope = [byte[]]([Text.Encoding]::ASCII.GetBytes('PKCX') + $cms.Encode())
        }
    } finally {
        for ($index = $crypto.Count - 1; $index -ge 0; $index--) { $crypto[$index].Dispose() }
    }
}

function Write-Archive([string] $Path, [Collections.IDictionary] $Files) {
    $archive = [IO.Compression.ZipFile]::Open($Path, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($entry in $Files.GetEnumerator()) {
            $writer = $archive.CreateEntry($entry.Key).Open()
            try {
                $bytes = $entry.Value
                if ($bytes -is [string]) { $bytes = [Text.Encoding]::UTF8.GetBytes($bytes) }
                $writer.Write($bytes, 0, $bytes.Length)
            } finally { $writer.Dispose() }
        }
    } finally { $archive.Dispose() }
}

$gui = 'Fixture GUI bytes'
$cli = 'Fixture CLI bytes'
$ciZip = Join-Path $directory $zipName
Write-Archive $ciZip ([ordered]@{
    'texzi-app.exe' = $gui
    'texzi.exe' = $cli
    'build-identity.txt' = "commit=$commit`nrun=$runId`nattempt=$attempt`ntarget=x86_64-pc-windows-msvc`nversion=0.6.0`n"
    'SHA256SUMS.txt' = "$(Get-TextDigest $gui)  texzi-app.exe`n$(Get-TextDigest $cli)  texzi.exe`n"
})
$zipHash = Get-Digest $ciZip
$portableChecksum = Join-Path $directory 'SHA256SUMS.txt'
[IO.File]::WriteAllText($portableChecksum, "$zipHash  $zipName`n", [Text.Encoding]::ASCII)

$goodManifest = @'
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">
  <Identity Name="Fixture.Texzi" Publisher="CN=Fixture Publisher" ProcessorArchitecture="x64" Version="0.6.0.0" />
  <Applications><Application Id="Texzi" Executable="texzi-app.exe" EntryPoint="Windows.FullTrustApplication" /></Applications>
</Package>
'@
$fixtureCms = New-FixtureCms
$otherCms = New-FixtureCms
$signer = $fixtureCms.SignerSha256
$goodEnvelope = $fixtureCms.Envelope

function New-SealFixture {
    param(
        [Parameter(Mandatory)] [string] $Name,
        [string] $Manifest = $goodManifest,
        [byte[]] $Signature = $goodEnvelope,
        [hashtable] $SealOverrides = @{},
        [string] $ChecksumSuffix = '',
        [switch] $DuplicateSealKey
    )
    $fixture = Join-Path $testRoot $Name
    $null = [IO.Directory]::CreateDirectory($fixture)
    [IO.File]::Copy($ciZip, (Join-Path $fixture $zipName))
    $msix = Join-Path $fixture $msixName
    Write-Archive $msix ([ordered]@{
        'AppxManifest.xml' = $Manifest
        'AppxSignature.p7x' = $Signature
        'texzi-app.exe' = $gui
        'texzi.exe' = $cli
    })
    $msixHash = Get-Digest $msix
    $checksum = Join-Path $fixture 'SHA256SUMS.txt'
    [IO.File]::WriteAllText($checksum, "$zipHash  $zipName`r`n$msixHash  $msixName`r`n$ChecksumSuffix", [Text.Encoding]::ASCII)
    $seal = [ordered]@{
        SchemaVersion = 1
        Commit = $commit
        RunId = $runId
        RunAttempt = $attempt
        Tag = $tag
        Target = 'x86_64-pc-windows-msvc'
        ZipName = $zipName
        ZipSha256 = $zipHash
        MsixName = $msixName
        MsixSha256 = $msixHash
        ChecksumSha256 = Get-Digest $checksum
        ManifestSha256 = Get-TextDigest $Manifest
        SignatureSha256 = Get-ByteDigest $Signature
        SignerSha256 = $signer
        PackageName = 'Fixture.Texzi'
        Publisher = 'CN=Fixture Publisher'
        ApplicationId = 'Texzi'
    }
    foreach ($key in $SealOverrides.Keys) { $seal[$key] = $SealOverrides[$key] }
    $sealJson = $seal | ConvertTo-Json
    if ($DuplicateSealKey) { $sealJson = $sealJson -replace '^\{', ('{"RunId":"' + $runId + '",') }
    $sealPath = Join-Path $fixture 'release-seal.json'
    [IO.File]::WriteAllText($sealPath, $sealJson + "`n", [Text.UTF8Encoding]::new($false))
    @{
        SealedDirectory = $fixture
        ApprovedSealSha256 = Get-Digest $sealPath
        ApprovedMsixSha256 = $msixHash
        ApprovedSignerSha256 = $signer
    }
}

function Add-MockAsset([string] $Path) {
    $name = Split-Path $Path -Leaf
    if (@($assets | Where-Object name -EQ $name).Count) { throw "Mock overwrite was attempted: $name" }
    $assets.Add([pscustomobject]@{ name = $name; digest = 'sha256:' + (Get-Digest $Path); state = 'uploaded' })
}

# Shadow gh in this script scope. Every accepted command works only with the fixture state.
function gh {
    $commandArguments = [string[]]$args.Clone()
    $requests.Add($commandArguments)
    $endpoint = if ($args.Count -ge 2) { $args[1] }
    if ($args[0] -eq 'api') {
        switch -CaseSensitive ($endpoint) {
            "repos/$repository/actions/runs/$runId/attempts/$attempt" {
                $run = @{
                    path = '.github/workflows/windows-ci.yml'
                    event = 'push'
                    head_branch = 'main'
                    conclusion = 'success'
                    head_repository = @{ full_name = $repository }
                    head_sha = $commit
                    html_url = $runUrl
                }
                foreach ($key in $mockState.runOverride.Keys) { $run[$key] = $mockState.runOverride[$key] }
                $run | ConvertTo-Json -Compress
                return
            }
            "repos/$repository/git/ref/tags/$tag" {
                @{ object = @{ type = 'commit'; sha = $mockState.tagOverride } } | ConvertTo-Json -Compress
                return
            }
            "repos/$repository/compare/$commit...${env:GITHUB_SHA}" {
                @{ status = 'identical'; merge_base_commit = @{ sha = $commit } } | ConvertTo-Json -Compress
                return
            }
            "repos/$repository/releases?per_page=100" {
                if ($mockState.draft) { $mockState.draft | ConvertTo-Json -Compress }
                return
            }
            "repos/$repository/releases/42/assets?per_page=100" {
                $assets | ForEach-Object { $_ | ConvertTo-Json -Compress }
                return
            }
        }
    }
    if ($args[0] -eq 'run' -and $endpoint -eq 'download') {
        if (($args[2] -ne $runId) -or ("texzi-win-x64-$commit-attempt-$attempt" -cnotin $args)) {
            throw 'Mock requested the wrong Actions artifact.'
        }
        $destination = $args[[array]::IndexOf($args, '--dir') + 1]
        $null = [IO.Directory]::CreateDirectory($destination)
        [IO.File]::Copy($ciZip, (Join-Path $destination $zipName))
        [IO.File]::Copy($portableChecksum, (Join-Path $destination 'SHA256SUMS.txt'))
        if ($mockState.corruptCiZip) { [IO.File]::AppendAllText((Join-Path $destination $zipName), 'bad CI bytes') }
        return
    }
    if ($args[0] -eq 'release' -and $args[2] -eq $tag -and $endpoint -in 'create', 'upload') {
        if ('--clobber' -in $args) { throw 'Mock was asked to overwrite a Release asset.' }
        if ($endpoint -eq 'create') {
            if ($mockState.draft -or @('--draft', '--verify-tag', '--latest=false' | Where-Object { $_ -notin $commandArguments }).Count) {
                throw 'Mock Release creation requires a new draft with an existing tag and latest disabled.'
            }
            $mockState.draft = [pscustomobject]@{
                id = 42
                draft = $true
                prerelease = $false
                body = $args[[array]::IndexOf($args, '--notes') + 1]
                html_url = "https://example.invalid/$repository/releases/tag/$tag"
            }
        }
        if (!$mockState.draft -or !$mockState.draft.draft) { throw 'Mock upload requires an existing draft.' }
        for ($i = 3; $i -lt $args.Count -and $args[$i] -notlike '--*'; $i++) { Add-MockAsset $args[$i] }
        return
    }
    throw "Offline gh mock rejected an unknown command: $($args -join ' ')"
}

function Invoke-TestRelease([hashtable] $Installed = @{}, [switch] $VerifyOnly) {
    & $releaseScript -Tag $tag -RunId $runId -RunAttempt $attempt -ApprovedZipHash $zipHash @Installed -VerifyOnly:$VerifyOnly
}

function Confirm-Requests([string] $Name, [string[]] $ExpectedWrites = @()) {
    $writes = @($requests | Where-Object { $_[0] -eq 'release' } | ForEach-Object { $_[1] })
    if (($writes -join ',') -cne ($ExpectedWrites -join ',')) { throw "$Name produced wrong mock writes: $writes" }
    $results.Add([pscustomobject]@{ name = $Name; writes = $writes; requests = $requests.Count })
    $requests.Clear()
}

function Confirm-Rejection {
    param([string] $Name, [hashtable] $Installed = @{}, [string] $Message)
    try { Invoke-TestRelease $Installed }
    catch {
        if ($_.Exception.Message -notlike "*$Message*") { throw "$Name rejected for an unexpected reason: $_" }
        Confirm-Requests $Name
        return
    }
    throw "$Name was incorrectly accepted."
}

$previous = @{}
foreach ($variable in @('GITHUB_REF', 'GITHUB_REPOSITORY', 'GITHUB_SHA', 'TEMP', 'TMP')) {
    $previous[$variable] = [Environment]::GetEnvironmentVariable($variable)
}
try {
    $env:GITHUB_REF = 'refs/heads/main'
    $env:GITHUB_REPOSITORY = $repository
    $env:GITHUB_SHA = $commit
    $env:TEMP = $testRoot
    $env:TMP = $testRoot
    if ((Get-Command gh -ErrorAction Stop).CommandType -ne 'Function') { throw 'Offline mock was not installed.' }

    $signed = New-SealFixture -Name 'signed fixture [ascii]'
    Invoke-TestRelease -VerifyOnly
    Confirm-Requests 'portable verify'
    Invoke-TestRelease
    Confirm-Requests 'portable create' 'create'
    if (($assets.name -join ',') -cne "$zipName,SHA256SUMS.txt") { throw 'Portable release must keep the original two assets.' }
    Invoke-TestRelease
    Confirm-Requests 'portable retry'
    Confirm-Rejection -Name 'sealed retry cannot change a portable draft' -Installed $signed -Message 'approved build identity'

    $mockState.draft = $null
    $assets.Clear()
    Invoke-TestRelease $signed -VerifyOnly
    Confirm-Requests 'sealed verify'
    Invoke-TestRelease $signed
    Confirm-Requests 'sealed create' 'create'
    if (($assets.name -join ',') -cne ($names -join ',')) { throw 'The sealed draft needs exactly three assets.' }
    $approvedAssets = @($assets | ForEach-Object { $_.psobject.Copy() })
    $assets.RemoveAt(2)
    $assets.RemoveAt(1)
    Confirm-Rejection -Name 'portable retry cannot poison an incomplete MSIX draft' -Message 'expects the approved MSIX'
    Invoke-TestRelease $signed
    Confirm-Requests 'sealed resume uploads only missing files' 'upload'
    if (($assets.digest -join ',') -cne ($approvedAssets.digest -join ',')) { throw 'Resumed asset digests differ.' }
    Invoke-TestRelease $signed
    Confirm-Requests 'sealed retry with all three assets'

    $mockState.draft.draft = $false
    Confirm-Rejection -Name 'published release' -Installed $signed -Message 'unpublished draft'
    $mockState.draft.draft = $true
    foreach ($index in (0..2)) {
        $old = $assets[$index].digest
        $assets[$index].digest = 'sha256:' + ('F' * 64)
        Confirm-Rejection -Name "existing bad $($assets[$index].name)" -Installed $signed -Message 'mismatched SHA-256'
        $assets[$index].digest = $old
    }
    $assets.Add([pscustomobject]@{ name = 'SHA256SUMS-MSIX.txt'; digest = 'sha256:' + ('0' * 64); state = 'uploaded' })
    Confirm-Rejection -Name 'second remote checksum' -Installed $signed -Message 'outside the approved package'
    $assets.RemoveAt(3)
    $assets.Add($assets[1])
    Confirm-Rejection -Name 'duplicate remote MSIX' -Installed $signed -Message 'mismatched SHA-256'
    $assets.RemoveAt(3)
    $assets[1].state = 'starter'
    Confirm-Rejection -Name 'incomplete remote MSIX asset' -Installed $signed -Message 'mismatched SHA-256'
    $assets[1].state = 'uploaded'

    $invalidApproval = $signed.Clone()
    $invalidApproval.ApprovedSealSha256 = 'F' * 64
    Confirm-Rejection -Name 'wrong independent seal pin' -Installed $invalidApproval -Message 'independently approved seal'
    $invalidApproval = $signed.Clone()
    $invalidApproval.ApprovedSignerSha256 = 'F' * 64
    Confirm-Rejection -Name 'wrong independent signer pin' -Installed $invalidApproval -Message 'SignerSha256'
    $swapped = New-SealFixture -Name 'swapped-msix'
    [IO.File]::AppendAllText((Join-Path $swapped.SealedDirectory $msixName), 'unexpected payload')
    Confirm-Rejection -Name 'changed MSIX bytes' -Installed $swapped -Message 'independently approved package'
    $swapped = New-SealFixture -Name 'swapped-zip'
    [IO.File]::AppendAllText((Join-Path $swapped.SealedDirectory $zipName), 'unexpected payload')
    Confirm-Rejection -Name 'changed sealed CI ZIP' -Installed $swapped -Message 'differs from the approved Windows CI ZIP'
    $invalid = New-SealFixture -Name 'wrong-signed-envelope' -Signature $otherCms.Envelope -SealOverrides @{
        SignatureSha256 = Get-ByteDigest $goodEnvelope
    }
    Confirm-Rejection -Name 'wrong actual signature envelope' -Installed $invalid -Message 'signature envelope does not match'
    $invalid = New-SealFixture -Name 'wrong-signer-leaf' -Signature $otherCms.Envelope
    Confirm-Rejection -Name 'valid CMS by another leaf despite matching approval fields' -Installed $invalid -Message 'actual MSIX signing certificate'
    $invalid = New-SealFixture -Name 'invalid-signature-envelope' -Signature ([Text.Encoding]::ASCII.GetBytes('No envelope'))
    Confirm-Rejection -Name 'invalid signature envelope with matching digest' -Installed $invalid -Message 'Invalid MSIX signature envelope'
    $invalid = New-SealFixture -Name 'malformed-cms' -Signature ([Text.Encoding]::ASCII.GetBytes('PKCX not CMS'))
    Confirm-Rejection -Name 'malformed CMS with matching digest' -Installed $invalid -Message 'Invalid MSIX CMS signature'
    $changed = [byte[]]$goodEnvelope.Clone()
    $contentOffset = [Convert]::ToHexString($changed).IndexOf([Convert]::ToHexString($fixtureCms.Content), [StringComparison]::Ordinal)
    if ($contentOffset -lt 0 -or ($contentOffset % 2)) { throw 'CMS fixture payload marker was not found.' }
    $changed[$contentOffset / 2] = $changed[$contentOffset / 2] -bxor 1
    $invalid = New-SealFixture -Name 'tampered-cms' -Signature $changed
    Confirm-Rejection -Name 'invalid CMS signature with matching leaf and seal digest' -Installed $invalid -Message 'could not be cryptographically verified'
    $invalid = New-SealFixture -Name 'multiple-cms-leaves' -Signature (New-FixtureCms -SecondSigner).Envelope
    Confirm-Rejection -Name 'multiple signing leaves' -Installed $invalid -Message 'single identifiable signing certificate'
    $invalid = New-SealFixture -Name 'no-embedded-leaf' -Signature (New-FixtureCms -OmitLeaf).Envelope
    Confirm-Rejection -Name 'missing embedded signing leaf' -Installed $invalid -Message 'single identifiable signing certificate'
    $invalid = New-SealFixture -Name 'wrong-manifest-architecture' -Manifest ($goodManifest.Replace('"x64"', '"arm64"'))
    Confirm-Rejection -Name 'wrong actual manifest architecture' -Installed $invalid -Message 'manifest identity, x64 release version'
    $invalid = New-SealFixture -Name 'wrong-manifest-version' -Manifest ($goodManifest.Replace('"0.6.0.0"', '"0.6.1.0"'))
    Confirm-Rejection -Name 'wrong actual manifest version' -Installed $invalid -Message 'manifest identity, x64 release version'
    $invalid = New-SealFixture -Name 'wrong-manifest-publisher' -Manifest ($goodManifest.Replace('Fixture Publisher', 'Other Publisher'))
    Confirm-Rejection -Name 'wrong actual manifest publisher' -Installed $invalid -Message 'manifest identity, x64 release version'
    $invalid = New-SealFixture -Name 'wrong-seal-attempt' -SealOverrides @{ RunAttempt = '1' }
    Confirm-Rejection -Name 'seal points to another CI attempt' -Installed $invalid -Message 'RunAttempt'
    $invalid = New-SealFixture -Name 'wrong-seal-source-zip' -SealOverrides @{ ZipSha256 = 'F' * 64 }
    Confirm-Rejection -Name 'seal points to another CI payload' -Installed $invalid -Message 'ZipSha256'
    $invalid = New-SealFixture -Name 'duplicate-seal-key' -DuplicateSealKey
    Confirm-Rejection -Name 'ambiguous seal record' -Installed $invalid -Message 'one nonempty value for RunId'
    $invalid = New-SealFixture -Name 'duplicate-checksum-line' -ChecksumSuffix "$zipHash  $zipName`r`n"
    Confirm-Rejection -Name 'duplicate local checksum entry' -Installed $invalid -Message 'exact approved ZIP and MSIX in two lines'
    $invalid = New-SealFixture -Name 'two-checksum-files'
    [IO.File]::WriteAllText((Join-Path $invalid.SealedDirectory 'SHA256SUMS-OLD.txt'), 'other checksum')
    Confirm-Rejection -Name 'extra sealed file' -Installed $invalid -Message 'must contain only'
    $invalid = New-SealFixture -Name 'test-lab-package' -SealOverrides @{ PackageName = 'Texzi.UpdateLab' }
    Confirm-Rejection -Name 'test lab identity' -Installed $invalid -Message 'one production publisher'

    $mockState.runOverride = @{ event = 'pull_request' }
    Confirm-Rejection -Name 'non-main-build event' -Installed $signed -Message 'successful Windows CI push build from main'
    $mockState.runOverride = @{}
    $mockState.corruptCiZip = $true
    Confirm-Rejection -Name 'changed official CI ZIP in portable mode' -Message 'candidate ZIP SHA-256'
    Confirm-Rejection -Name 'changed official CI ZIP in installed mode' -Installed $signed -Message 'candidate ZIP SHA-256'
    $mockState.corruptCiZip = $false
    $mockState.tagOverride = '6' * 40
    Confirm-Rejection -Name 'tag points elsewhere' -Installed $signed -Message 'does not point to the selected CI commit'

    [pscustomobject]@{
        casesPassed = $results.Count
        powerShell = $PSVersionTable.PSVersion.ToString()
        transport = 'in-process offline gh mock'
        signing = 'real CMS from transient in-process RSA test keys; no production package signing, trust store call or installation'
        source = $releaseScript
        fixtureRoot = $testRoot
        cases = $results.ToArray()
    } | ConvertTo-Json -Depth 6
} finally {
    foreach ($variable in $previous.Keys) { [Environment]::SetEnvironmentVariable($variable, $previous[$variable]) }
}
