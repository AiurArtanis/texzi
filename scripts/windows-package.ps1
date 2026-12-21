$windowsTarget = 'x86_64-pc-windows-msvc'
$windowsPackageExecutables = @('texzi-app.exe', 'texzi.exe')

function Get-WindowsCandidateZipName([string] $Commit, [string] $Target) {
    $suffix = if ($Target -eq $windowsTarget) { '' } else { '-local' }
    "texzi-$($Commit.Substring(0, 7))-win-x64$suffix.zip"
}

function Get-CandidateEntry {
    param([IO.Compression.ZipArchive] $Archive, [string] $Name)

    $entries = @($Archive.Entries | Where-Object FullName -EQ $Name)
    if ($entries.Count -ne 1 -or $entries[0].FullName -cne $Name) {
        throw "The candidate ZIP must contain exactly one entry named $Name."
    }
    $entries[0]
}

function Read-CandidateEntry {
    param([IO.Compression.ZipArchive] $Archive, [string] $Name)

    $entry = Get-CandidateEntry $Archive $Name
    $reader = [IO.StreamReader]::new($entry.Open())
    try { $reader.ReadToEnd() } finally { $reader.Dispose() }
}

function Read-MsixSigningIdentity([IO.Compression.ZipArchive] $Archive) {
    Add-Type -AssemblyName System.Security.Cryptography.Pkcs
    $signature = (Get-CandidateEntry $Archive 'AppxSignature.p7x').Open()
    try {
        $bytes = [IO.MemoryStream]::new()
        try {
            $signature.CopyTo($bytes)
            $envelope = $bytes.ToArray()
        } finally { $bytes.Dispose() }
    } finally { $signature.Dispose() }
    if ($envelope.Length -le 4 -or [Text.Encoding]::ASCII.GetString($envelope, 0, 4) -cne 'PKCX') {
        throw 'Invalid MSIX signature envelope.'
    }
    $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
    try { $cms.Decode($envelope[4..($envelope.Length - 1)]) }
    catch [Security.Cryptography.CryptographicException] { throw 'Invalid MSIX CMS signature.' }
    if ($cms.SignerInfos.Count -ne 1) {
        throw 'The MSIX must carry a single identifiable signing certificate.'
    }
    $certificate = $cms.SignerInfos[0].Certificate
    if (!$certificate) {
        throw 'The MSIX must carry a single identifiable signing certificate.'
    }
    try {
        $fingerprint = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($certificate.RawData))
        $embeddedLeaf = $cms.Certificates | Where-Object {
            [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($_.RawData)) -ceq $fingerprint
        } | Select-Object -First 1
        if (!$embeddedLeaf) { throw 'The MSIX signing leaf must be embedded in the CMS signature.' }

        # Cryptographic verification uses the embedded leaf. Windows trust policy is checked by Seal.
        try { $cms.CheckSignature($true) }
        catch [Security.Cryptography.CryptographicException] {
            throw 'The MSIX CMS signature could not be cryptographically verified.'
        }
        [pscustomobject]@{
            Subject = $certificate.Subject
            SignerSha256 = $fingerprint
            SignatureSha256 = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($envelope))
            SelfIssued = [Convert]::ToHexString($certificate.SubjectName.RawData) -ceq
                [Convert]::ToHexString($certificate.IssuerName.RawData)
        }
    } finally { $certificate.Dispose() }
}

function Confirm-WindowsCandidate {
    param(
        [Parameter(Mandatory)] [string] $Directory,
        [Parameter(Mandatory)] [ValidatePattern('^[0-9a-f]{40}$')] [string] $Commit,
        [Parameter(Mandatory)] [string] $RunId,
        [Parameter(Mandatory)] [string] $RunAttempt,
        [ValidatePattern('^[0-9a-f]{64}$')] [string] $ApprovedZipHash,
        [ValidateSet('x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu')] [string] $Target = $windowsTarget
    )

    if ($Target -ne $windowsTarget -and ($RunId -cne 'local' -or $RunAttempt -cne 'local' -or $ApprovedZipHash)) {
        throw 'Only the MSVC build target may be an approved Windows CI candidate.'
    }
    $Directory = (Resolve-Path -LiteralPath $Directory).Path
    $zipName = Get-WindowsCandidateZipName $Commit $Target
    $zipPath = Join-Path $Directory $zipName
    $checksumPath = Join-Path $Directory 'SHA256SUMS.txt'
    $zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash
    $listedZipHash = (Get-Content -LiteralPath $checksumPath -Raw).Trim()
    if ($listedZipHash -ne "$zipHash  $zipName" -or ($ApprovedZipHash -and $ApprovedZipHash -ne $zipHash)) {
        throw 'The candidate ZIP SHA-256 does not match its checksum or the approved hash.'
    }

    $archive = [IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        $identity = ConvertFrom-StringData (Read-CandidateEntry $archive 'build-identity.txt')
        if ($identity.commit -ne $Commit -or $identity.run -ne $RunId -or
            $identity.attempt -ne $RunAttempt -or $identity.target -ne $Target) {
            throw 'The candidate build identity does not match the expected commit, run, attempt and target.'
        }
        $hashes = @{}
        $manifest = foreach ($name in $windowsPackageExecutables) {
            $entry = Get-CandidateEntry $archive $name
            $stream = $entry.Open()
            try { $hashes[$name] = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) }
            finally { $stream.Dispose() }
            "$($hashes[$name])  $name"
        }
        $listed = (Read-CandidateEntry $archive 'SHA256SUMS.txt').TrimEnd([char[]]"`r`n") -replace '\r\n', "`n"
        if ($listed -cne ($manifest -join "`n")) {
            throw 'The two EXE SHA-256 values do not match the checksum inside the candidate ZIP.'
        }
    } finally {
        $archive.Dispose()
    }

    [pscustomobject]@{
        ZipPath = $zipPath
        ChecksumPath = $checksumPath
        ZipSha256 = $zipHash
        Target = $Target
        ExeSha256 = $hashes['texzi-app.exe']
        CliExeSha256 = $hashes['texzi.exe']
    }
}

function New-WindowsCandidateZip([string] $Package, [string] $Destination) {
    $root = (Get-Item -LiteralPath $Package).FullName
    # Preserve Compress-Archive's directory traversal, explicit empty entries
    # and top-level file order. Only the standard Deflate effort changes.
    $archive = [IO.Compression.ZipFile]::Open(
        [IO.Path]::GetFullPath($Destination, $PWD.Path), [IO.Compression.ZipArchiveMode]::Create)
    try {
        $items = @(
            foreach ($directory in Get-ChildItem -LiteralPath $root -Directory) {
                Get-ChildItem -LiteralPath $directory.FullName -Recurse
            }
            Get-ChildItem -LiteralPath $root -File
        )
        foreach ($item in $items) {
            $name = [IO.Path]::GetRelativePath($root, $item.FullName).Replace('\', '/')
            if ($item.PSIsContainer) {
                if (!$item.GetFiles().Count) {
                    $entry = $archive.CreateEntry("$name/")
                    $entry.LastWriteTime = $item.LastWriteTime
                }
            } else {
                [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $archive, $item.FullName, $name, [IO.Compression.CompressionLevel]::SmallestSize)
            }
        }
    } finally {
        $archive.Dispose()
    }
}
