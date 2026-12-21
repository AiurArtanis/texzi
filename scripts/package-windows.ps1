param(
    [string] $OutputDirectory = 'dist',
    [ValidateSet('x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu')]
    [string] $Target = 'x86_64-pc-windows-msvc',
    [string] $LocalRustNoticesZip
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest
Set-Location (Split-Path $PSScriptRoot -Parent)

. "$PSScriptRoot/windows-package.ps1"
. "$PSScriptRoot/package-licenses.ps1"

function Copy-RustRuntimeNotices([string] $Zip, [string] $RustVersion, [string] $Destination) {
    $root = [IO.Path]::GetFullPath($Destination)
    $prefix = 'licenses/rust-runtime/'
    $boundary = $root + [IO.Path]::DirectorySeparatorChar
    $noticeArchive = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $Zip).Path)
    try {
        $noticeIdentity = ConvertFrom-StringData (Read-CandidateEntry $noticeArchive 'build-identity.txt')
        if ($noticeIdentity.rust -cne $RustVersion) { throw 'Use notices from the exact Rust compiler release.' }
        $notices = @($noticeArchive.Entries | Where-Object { $_.Name -and $_.FullName.StartsWith($prefix) })
        if (!$notices.Count) { throw 'The supplied ZIP is missing Rust runtime notices.' }
        foreach ($notice in $notices) {
            $output = [IO.Path]::GetFullPath([IO.Path]::Combine($root, $notice.FullName.Substring($prefix.Length)))
            if (!$output.StartsWith($boundary, [StringComparison]::OrdinalIgnoreCase)) {
                throw 'Invalid path in Rust runtime notices.'
            }
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($output)) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($notice, $output, $false)
        }
    } finally {
        $noticeArchive.Dispose()
    }
}

$commit = (git rev-parse HEAD).Trim()
if ($env:GITHUB_SHA -and $commit -ne $env:GITHUB_SHA) { throw 'Checkout SHA mismatch.' }
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Choose a new package output directory.' }
if ($Target -ne $windowsTarget -and ($env:GITHUB_ACTIONS -or $env:GITHUB_SHA -or $env:GITHUB_RUN_ID -or $env:GITHUB_RUN_ATTEMPT)) {
    throw 'The GNU target is for local package testing only.'
}
if ($LocalRustNoticesZip -and $Target -eq $windowsTarget) {
    throw 'The MSVC package must use the installed Rust toolchain notices.'
}
$runId = $env:GITHUB_RUN_ID ?? 'local'
$runAttempt = $env:GITHUB_RUN_ATTEMPT ?? 'local'
$metadataOptions = @('metadata', '--locked', '--format-version', '1', '--filter-platform', $Target)
if ($Target -ne $windowsTarget) { $metadataOptions += '--offline' }
$metadata = (cargo @metadataOptions) | ConvertFrom-Json
$binaries = Join-Path $metadata.target_directory "$Target/release"
$executables = @($windowsPackageExecutables | ForEach-Object { Join-Path $binaries $_ })
foreach ($exe in $executables) {
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing release binary $exe." }
}
$package = Join-Path $OutputDirectory 'package'
$licenses = Join-Path $package 'licenses'
New-Item -Path $licenses -ItemType Directory | Out-Null

Copy-Item -LiteralPath $executables -Destination $package
$appVersion = ($metadata.packages | Where-Object name -CEQ 'texzi-app').version
$reportedVersion = @(& (Join-Path $package 'texzi.exe') --version)
if ($reportedVersion.Count -ne 1 -or $reportedVersion[0] -cne "texzi $appVersion") {
    throw "Packaged texzi --version must report texzi $appVersion."
}
python scripts/verify-windows-identity.py --exe (Join-Path $package 'texzi-app.exe') `
    --cli-exe (Join-Path $package 'texzi.exe') --ico crates/texzi-app/assets/app.ico `
    --report (Join-Path $OutputDirectory 'windows-identity.json')
Copy-Item -LiteralPath 'LICENSE' -Destination $package
Copy-Item -LiteralPath 'docs/WINDOWS_RUN.md' -Destination (Join-Path $package 'RUN.md')
Copy-Item -LiteralPath 'crates/texzi-app/assets/README.md' -Destination (Join-Path $licenses 'app-icon-provenance.md')
$origamiNotice = Join-Path $licenses 'origami-icon'
$null = New-Item -Path $origamiNotice -ItemType Directory
Copy-Item -LiteralPath 'crates/texzi-app/assets/origami-icons/LICENSE' -Destination $origamiNotice
Copy-Item -LiteralPath 'docs/t05/LICENSE-SOURCES.json' -Destination (Join-Path $licenses 'supplemental-rich-sources.json')
Copy-Item -LiteralPath 'docs/tx00/licenses' -Destination (Join-Path $licenses 'supplemental') -Recurse
$sbom = @(Copy-DependencyLicenses -Metadata $metadata -Destination $licenses -ProjectLicense LICENSE |
    ForEach-Object {
        if ($_.id -like 'path+file:*') { $_.id = "path:$($_.name)@$($_.version)" }
        $_
    })
ConvertTo-Json -InputObject $sbom -Depth 6 |
    Set-Content -LiteralPath (Join-Path $package 'sbom.json') -Encoding utf8
$rustVersion = (rustc --version).Trim()
$rustNotices = Join-Path $licenses 'rust-runtime'
if ($LocalRustNoticesZip) {
    Copy-RustRuntimeNotices $LocalRustNoticesZip $rustVersion $rustNotices
} else {
    $sysroot = (rustc --print sysroot).Trim()
    Copy-Item -LiteralPath (Join-Path $sysroot 'share/doc/rust') -Destination $rustNotices -Recurse
}
if ($Target -ne $windowsTarget) {
    $clang = (Get-Command x86_64-w64-mingw32-clang -CommandType Application | Select-Object -First 1).Source
    $llvmRoot = Split-Path (Split-Path $clang -Parent) -Parent
    $mingwNotices = Join-Path $llvmRoot 'x86_64-w64-mingw32/share/mingw32'
    Copy-Item -LiteralPath $mingwNotices -Destination (Join-Path $licenses 'mingw-w64-runtime') -Recurse
}

@(
    "commit=$commit"
    "version=$appVersion"
    "target=$Target"
    "run=$runId"
    "attempt=$runAttempt"
    "image=$env:ImageOS/$env:ImageVersion"
    "rust=$rustVersion"
    "msvc=$($env:VCToolsVersion)"
    "sdk=$(($env:WindowsSDKVersion ?? '').TrimEnd('\'))"
) | Set-Content -LiteralPath (Join-Path $package 'build-identity.txt') -Encoding ascii
$windowsPackageExecutables | ForEach-Object {
    $hash = (Get-FileHash -LiteralPath (Join-Path $package $_) -Algorithm SHA256).Hash
    "$hash  $_"
} | Set-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt') -Encoding ascii

$zipName = Get-WindowsCandidateZipName $commit $Target
$zipPath = Join-Path $OutputDirectory $zipName
$compression = [Diagnostics.Stopwatch]::StartNew()
Compress-Archive -Path (Join-Path $package '*') -DestinationPath $zipPath
$compression.Stop()
# A build-log measurement only. The candidate and its file list stay unchanged.
python scripts/windows_size.py $zipPath --compression-ms $compression.ElapsedMilliseconds
$zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash
"$zipHash  $zipName" | Set-Content -LiteralPath (Join-Path $OutputDirectory 'SHA256SUMS.txt') -Encoding ascii
Confirm-WindowsCandidate -Directory $OutputDirectory -Commit $commit -RunId $runId -RunAttempt $runAttempt -Target $Target
